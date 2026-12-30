//! The real network, clock and threads around a [`Member`].
//!
//! The first thread of the program has the [`Member`] and the disk to itself. The others only bring it
//! what comes in and carry away what goes out, and it never waits for any of them:
//!
//! * two for each other node, which connect to it and send what waits for it: one for what is big and one
//!   for the rest, which so never has to wait behind something big,
//! * two for each connection that somebody opened to us, one that reads and one that writes.
//!
//! What a node says to another one goes over the connection that it opened itself. The other one sends a
//! dot back now and then, so a way that is cut somewhere is noticed soon.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::OsStr;
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use crate::crc;
use crate::error::{Doing, Error, Result};
use crate::folder::{Folder, RealFolder};
use crate::node::client::{self, add_answer, answer_len, Lines, Unread, RETRY};
use crate::node::journal;
use crate::node::member::{Clock, Member, Out};
use crate::node::message::{frame, Body, Message, Op, Reply, FRAME, MAX_MESSAGE};

const MAX_NODES: usize = 7;
/// So many clients at least can be connected. When there are more, the one that has been silent for the
/// longest time has to go: often it is one whose computer was switched off.
const MAX_CLIENTS: usize = 256;
/// The member does so much at most before it writes to the disk.
const ROUND_BYTES: usize = 2 << 20;
const ROUND_EVENTS: usize = 4096;

const CONNECT: Duration = Duration::from_secs(1);
/// A connection between nodes on which nothing moves for so long is dead.
const DEAD: Duration = Duration::from_secs(3);
/// So often a node says something, if there is nothing else to say.
const IDLE: Duration = Duration::from_millis(300);
/// A leader that waits for its disk stays the leader for so long. If it takes longer, the disk may hang.
const BUSY: Clock = 3000;
const DOTS: Duration = Duration::from_millis(300);
/// When another node can't be reached for so long, it is worth a message.
const WORTH_SAYING: Duration = Duration::from_secs(3);
/// The same message comes again after this time at the earliest.
const SAID: Duration = Duration::from_secs(60);
/// A message with more bytes than this is big.
const BIG: usize = 4 << 10;
/// Between two steps of the member, this much time says that its disk hangs. Then a client gets its
/// `retry`, and a bit earlier the member already leaves alone what it hasn't begun.
const HANGS: Clock = 4000;
const HANGS_FOR_SURE: Clock = 4500;

/// How a connection of another node starts. No line of a client starts like this.
const NODE: &[u8] = b"\0minikv node 1\n";

/// The list of nodes, and which one this is.
pub struct Nodes {
    me: usize,
    list: String,
    addresses: Vec<String>,
}

impl Nodes {
    pub fn parse(id: &[u8], list: &[u8]) -> std::result::Result<Nodes, String> {
        let list = std::str::from_utf8(list).map_err(|_| "the list of nodes isn't text")?;
        let addresses: Vec<String> = list.split(',').map(String::from).collect();
        if addresses.len() > MAX_NODES {
            return Err(format!("a group has at most {MAX_NODES} nodes"));
        }
        for (i, address) in addresses.iter().enumerate() {
            let parts = address.rsplit_once(':').filter(|(host, port)| {
                let digits = port.bytes().all(|b| b.is_ascii_digit());
                let host = !host.is_empty() && !host.contains(|c: char| c.is_whitespace());
                host && digits && port.parse().is_ok_and(|port: u16| port > 0)
            });
            if parts.is_none() {
                return Err(format!("this is no address like host:port: {address:?}"));
            }
            if addresses[..i].contains(address) {
                return Err(format!("{address} is in the list twice"));
            }
        }
        let me = std::str::from_utf8(id).ok();
        let me = me.filter(|id| id.bytes().all(|b| b.is_ascii_digit()));
        let me = me.and_then(|id| id.parse().ok());
        let me = me.filter(|me| *me < addresses.len()).ok_or_else(|| {
            let last = addresses.len() - 1;
            format!("ID is the place of this node in the list, here from 0 to {last}")
        })?;
        Ok(Nodes {
            me,
            list: list.into(),
            addresses,
        })
    }

    fn name(&self, node: usize) -> String {
        format!("node {node} ({})", self.addresses[node])
    }
}

enum Event {
    /// And when it came.
    Message(Message, Clock),
    Ask {
        ops: Vec<Op>,
        since: Clock,
        reply: Sender<Reply>,
    },
    /// A way to another node works now, or it doesn't any more.
    Link(usize, Way, bool),
    /// The same for a way from another node.
    LostFrom(usize),
}

/// Two connections go to each other node.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    Small,
    Big,
}

impl Event {
    fn bytes(&self) -> usize {
        let ops = match self {
            Event::Ask { ops, .. } => ops,
            Event::Message(
                Message {
                    body: Body::Forward { ops, .. },
                    ..
                },
                _,
            ) => ops,
            _ => return 0,
        };
        ops.iter().map(Op::bytes).sum()
    }
}

/// What all threads share.
struct Net {
    nodes: Nodes,
    start: Instant,
    /// When something came from each node the last time.
    heard: Vec<AtomicU64>,
    /// Since when the member is at its present step, mostly with its disk. 0 if it waits for something
    /// to do.
    busy_since: AtomicU64,
    /// All bytes that clients didn't read yet.
    unread: Arc<AtomicUsize>,
    clients: Mutex<BTreeMap<u64, Arc<Client>>>,
    said: Mutex<HashMap<String, Instant>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Net {
    /// 0 is left free.
    fn now(&self) -> Clock {
        1 + self.start.elapsed().as_millis() as Clock
    }

    /// The same in microseconds.
    fn exactly_now(&self) -> u64 {
        1 + self.start.elapsed().as_micros() as u64
    }

    /// Tells the person, but not the same thing again and again.
    fn say(&self, what: &str) {
        let mut said = lock(&self.said);
        said.retain(|_, at| at.elapsed() < SAID);
        if !said.contains_key(what) {
            said.insert(what.into(), Instant::now());
            // In one piece, because several nodes may write to the same place.
            let _ = io::stderr().write_all(format!("minikv: {what}\n").as_bytes());
        }
    }
}

fn start_thread(work: impl FnOnce() + Send + 'static) -> io::Result<()> {
    let thread = thread::Builder::new().stack_size(256 << 10);
    thread.spawn(work).map(|_| ())
}

fn random() -> io::Result<u64> {
    let mut bytes = [0; 8];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(u64::from_le_bytes(bytes))
}

fn open_member(
    dir: &OsStr,
    nodes: &Nodes,
    now: Clock,
) -> Result<(Member<RealFolder>, std::fs::File)> {
    const OPENING: &str = "opening the folder of the node";
    let hold = |folder: &RealFolder| match folder.hold(journal::FILE) {
        Err(e) if e.kind() == ErrorKind::ResourceBusy => Err(Error::Refused(
            "another program works with the folder of this node: does it run already?".into(),
        )),
        held => held.doing(OPENING),
    };
    let folder = RealFolder::open_or_make(dir).doing(OPENING)?;
    // This lock is only for the start. Other commands shall not wait for as long as the node runs.
    folder.lock(true).doing(OPENING)?;
    let held = hold(&folder)?;
    let own = RealFolder::open_or_make(dir).doing(OPENING)?;
    let seed = random().doing("asking the system for a random number")?;
    let member = Member::open(own, nodes.me, &nodes.list, seed, now)?;
    let held = match held {
        Some(held) => held,
        None => hold(&folder)?.ok_or_else(|| {
            Error::Refused("the file of the node is gone right after it was made".into())
        })?,
    };
    folder.unlock().doing(OPENING)?;
    Ok((member, held))
}

/// All addresses that the name stands for, because we don't know which one a client takes.
fn listen(address: &str) -> io::Result<Vec<TcpListener>> {
    let mut listeners = Vec::new();
    let mut failed = io::Error::from(ErrorKind::AddrNotAvailable);
    for address in address.to_socket_addrs()? {
        match TcpListener::bind(address) {
            Ok(listener) => listeners.push(listener),
            // The same address can be there twice.
            Err(e) if listeners.is_empty() || e.kind() != ErrorKind::AddrInUse => failed = e,
            Err(_) => {}
        }
    }
    match listeners.is_empty() {
        true => Err(failed),
        false => Ok(listeners),
    }
}

/// Runs a node until somebody stops the program, or until there is trouble.
pub fn run(dir: &OsStr, nodes: Nodes) -> Result<u8> {
    let net = Arc::new(Net {
        start: Instant::now(),
        heard: nodes.addresses.iter().map(|_| AtomicU64::new(0)).collect(),
        busy_since: AtomicU64::new(0),
        unread: Arc::default(),
        clients: Mutex::default(),
        said: Mutex::default(),
        nodes,
    });
    let (mut member, _held) = open_member(dir, &net.nodes, net.now())?;

    let (events, incoming) = mpsc::channel();
    let own = &net.nodes.addresses[net.nodes.me];
    let listeners = listen(own).doing(&format!("listening on {own}"))?;
    const STARTING: &str = "starting a thread";
    for listener in listeners {
        let (net, events) = (net.clone(), events.clone());
        start_thread(move || accept(&net, &listener, &events)).doing(STARTING)?;
    }
    let mut outboxes = Vec::new();
    for node in 0..net.nodes.addresses.len() {
        let mut both = Vec::new();
        for way in [Way::Small, Way::Big] {
            let outbox = Arc::new(Outbox::default());
            both.push(outbox.clone());
            if node != net.nodes.me {
                let (net, events) = (net.clone(), events.clone());
                start_thread(move || connect(&net, node, way, &outbox, &events)).doing(STARTING)?;
            }
        }
        outboxes.push(both);
    }
    let mut work = Work {
        net: &net,
        ways: vec![[false; 2]; outboxes.len()],
        outboxes,
        asks: HashMap::new(),
        next: 0,
    };
    work.go_on(&mut member, &incoming)
}

/// What the first thread does.
struct Work<'n> {
    net: &'n Net,
    /// For each node, the small way and the big one.
    outboxes: Vec<Vec<Arc<Outbox>>>,
    ways: Vec<[bool; 2]>,
    asks: HashMap<u64, Sender<Reply>>,
    next: u64,
}

impl Work<'_> {
    /// Lets the member do its work, for ever.
    fn go_on(&mut self, member: &mut Member<RealFolder>, incoming: &Receiver<Event>) -> Result<u8> {
        let net = self.net;
        loop {
            net.busy_since.store(0, Relaxed);
            let mut event = match incoming.recv_timeout(Duration::from_millis(20)) {
                Ok(event) => Some(event),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => unreachable!("we keep a sender ourselves"),
            };
            net.busy_since.store(net.now(), Relaxed);
            let (mut events, mut bytes) = (0, 0);
            while let Some(this) = event.take() {
                events += 1;
                bytes += this.bytes();
                self.take(member, this)?;
                self.done(member);
                if events < ROUND_EVENTS && bytes < ROUND_BYTES {
                    event = incoming.try_recv().ok();
                }
            }
            for (node, heard) in net.heard.iter().enumerate() {
                member.heard(heard.load(Relaxed), node);
            }
            member.tick(net.now())?;
            self.done(member);
            member.round(net.now())?;
            self.done(member);
            member.save(net.now())?;
            self.done(member);
        }
    }

    fn take(&mut self, member: &mut Member<RealFolder>, event: Event) -> Result<()> {
        match event {
            Event::Message(message, came) => member.message(self.net.now(), came, message)?,
            Event::Link(node, way, works) => {
                let ways = &mut self.ways[node];
                ways[way as usize] = works;
                member.link(node, *ways == [true; 2]);
            }
            Event::LostFrom(node) => member.lost_from(node),
            Event::Ask { ops, since, reply } => {
                self.next += 1;
                self.asks.insert(self.next, reply);
                member.ask(self.next, ops, since);
            }
        }
        Ok(())
    }

    /// After each step: carries away what the member has to say.
    fn done(&mut self, member: &mut Member<RealFolder>) {
        let now = self.net.now();
        let since = self.net.busy_since.swap(now, Relaxed);
        if now >= since + HANGS {
            member.too_late_for(now);
        }
        for out in member.take_out() {
            match out {
                Out::Send(node, message) => {
                    let is_beat = matches!(message.body, Body::Beat { .. });
                    let bytes = message.to_bytes();
                    let way = if bytes.len() > BIG {
                        Way::Big
                    } else {
                        Way::Small
                    };
                    self.outboxes[node][way as usize].put(bytes, is_beat);
                }
                Out::Say(what) => self.net.say(&what),
                Out::Answer(number, reply) => {
                    // The client may be gone.
                    let _ = self.asks.remove(&number).map(|to| to.send(reply));
                }
            }
        }
    }
}

/// What waits for another node.
#[derive(Default)]
struct Outbox {
    waiting: Mutex<Waiting>,
    changed: Condvar,
}

#[derive(Default)]
struct Waiting {
    /// Somebody takes it away.
    open: bool,
    /// What is on the way can't arrive any more.
    broken: bool,
    messages: VecDeque<Vec<u8>>,
    last_is_beat: bool,
}

impl Outbox {
    /// The member never has much on its way, so nothing gets thrown away as long as the way works.
    fn put(&self, message: Vec<u8>, is_beat: bool) {
        let mut waiting = lock(&self.waiting);
        if !waiting.open {
            return;
        }
        // The newer beat says all that the older one did.
        if is_beat && waiting.last_is_beat {
            waiting.messages.pop_back();
        }
        waiting.last_is_beat = is_beat;
        waiting.messages.push_back(message);
        self.changed.notify_all();
    }

    /// Whatever waited is thrown away.
    fn set_open(&self, open: bool) {
        *lock(&self.waiting) = Waiting {
            open,
            ..Waiting::default()
        };
    }

    fn set_broken(&self) {
        lock(&self.waiting).broken = true;
        self.changed.notify_all();
    }

    /// `None` when the way is broken. After a while without a message, `idle` says what to send.
    fn take(&self, idle: impl Fn() -> Vec<u8>) -> Option<Vec<u8>> {
        let nothing = |w: &mut Waiting| w.messages.is_empty() && !w.broken;
        let waiting = self
            .changed
            .wait_timeout_while(lock(&self.waiting), IDLE, nothing);
        let mut waiting = waiting.unwrap_or_else(|e| e.into_inner()).0;
        if waiting.broken {
            return None;
        }
        let message = waiting.messages.pop_front();
        waiting.last_is_beat &= !waiting.messages.is_empty();
        Some(message.unwrap_or_else(idle))
    }
}

/// Bytes with their length and checksum in front, like a message.
fn framed(bytes: &[u8]) -> Vec<u8> {
    let mut framed = (bytes.len() as u32).to_le_bytes().to_vec();
    framed.extend_from_slice(&crc::update(crc::START, bytes).to_le_bytes());
    framed.extend_from_slice(bytes);
    framed
}

/// Reads such bytes. `came` is called whenever a part of them is there.
fn read_framed(from: &mut impl BufRead, came: &mut dyn FnMut(usize)) -> io::Result<(Vec<u8>, u64)> {
    let mut start = [0; FRAME];
    from.read_exact(&mut start)?;
    let (len, check) = frame(start);
    if len > MAX_MESSAGE {
        return Err(ErrorKind::InvalidData.into());
    }
    came(len);
    // The memory comes with the bytes, whatever the length says.
    let mut bytes = Vec::new();
    while bytes.len() < len {
        let part = from.fill_buf()?;
        if part.is_empty() {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        let more = part.len().min(len - bytes.len());
        bytes.extend_from_slice(&part[..more]);
        from.consume(more);
        came(len);
    }
    Ok((bytes, check))
}

/// Keeps a connection to another node, and sends what waits for it.
fn connect(net: &Net, node: usize, way: Way, outbox: &Outbox, events: &Sender<Event>) {
    let name = net.nodes.name(node);
    let mut away_since = Instant::now();
    let mut said = false;
    loop {
        match open_way(net, node) {
            Ok(stream) => {
                if std::mem::take(&mut said) {
                    net.say(&format!("{name} is there"));
                }
                outbox.set_open(true);
                let _ = events.send(Event::Link(node, way, true));
                send_messages(net, &stream, outbox);
                outbox.set_open(false);
                let _ = events.send(Event::Link(node, way, false));
                away_since = Instant::now();
            }
            Err(e) => {
                // Once is enough for both ways.
                if away_since.elapsed() >= WORTH_SAYING && !said && way == Way::Small {
                    said = true;
                    net.say(&format!("{name} can't be reached: {e}"));
                }
            }
        }
        thread::sleep(Duration::from_millis(200));
    }
}

/// Says that the node is there, but has no time for a message.
const AT_WORK: &[u8] = b"w";
const WELCOME: u8 = b'+';
const OTHER_LIST: u8 = b'l';
const OTHER_PLACE: u8 = b'p';

/// Connects, and makes sure that it is the right one.
fn open_way(net: &Net, node: usize) -> io::Result<TcpStream> {
    let mut failed = io::Error::from(ErrorKind::AddrNotAvailable);
    let addresses = net.nodes.addresses[node].to_socket_addrs()?;
    let mut streams = addresses.filter_map(|address| {
        let stream = TcpStream::connect_timeout(&address, CONNECT);
        stream.map_err(|e| failed = e).ok()
    });
    let Some(stream) = streams.next() else {
        return Err(failed);
    };
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(DEAD))?;
    stream.set_write_timeout(Some(DEAD))?;
    let mut first = NODE.to_vec();
    let mut intro = vec![net.nodes.me as u8, node as u8];
    intro.extend_from_slice(net.nodes.list.as_bytes());
    first.extend(framed(&intro));
    (&stream).write_all(&first)?;
    let mut answer = [0];
    (&stream).read_exact(&mut answer)?;
    let wrong = match answer[0] {
        WELCOME => return Ok(stream),
        OTHER_LIST => "it was started with another list of nodes",
        OTHER_PLACE => "it was started as another node of the list",
        _ => "it is no node",
    };
    Err(io::Error::other(wrong))
}

/// Until the connection breaks.
fn send_messages(net: &Net, stream: &TcpStream, outbox: &Outbox) {
    // The other node only looks whether there is anything in it.
    let idle = || {
        let since = net.busy_since.load(Relaxed);
        let busy = since > 0 && net.now() < since + BUSY;
        framed(if busy { AT_WORK } else { &[] })
    };
    thread::scope(|scope| {
        let reader = thread::Builder::new().stack_size(128 << 10);
        let started = reader.spawn_scoped(scope, || {
            let mut dots = [0; 64];
            // Fails also when no dot came for a while.
            while matches!((&*stream).read(&mut dots), Ok(1..)) {}
            outbox.set_broken();
            let _ = stream.shutdown(Shutdown::Both);
        });
        if started.is_ok() {
            while let Some(message) = outbox.take(idle) {
                if (&*stream).write_all(&message).is_err() {
                    break;
                }
            }
        }
        let _ = stream.shutdown(Shutdown::Both);
    });
}

/// Somebody who opened a connection to us.
struct Client {
    stream: TcpStream,
    unread: Unread,
    /// Since when we wait for its next line, or 0 if we don't.
    silent_since: AtomicU64,
    is_node: AtomicBool,
}

fn accept(net: &Arc<Net>, listener: &TcpListener, events: &Sender<Event>) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let Ok((stream, _)) = listener.accept() else {
            // Perhaps there are too many open files at the moment.
            thread::sleep(Duration::from_millis(50));
            continue;
        };
        let client = Arc::new(Client {
            stream,
            unread: Unread::new(net.unread.clone()),
            silent_since: AtomicU64::new(net.exactly_now()),
            is_node: AtomicBool::new(false),
        });
        let number = NEXT.fetch_add(1, Relaxed);
        if !make_room(net) {
            continue;
        }
        lock(&net.clients).insert(number, client.clone());
        let (shared, events) = (net.clone(), events.clone());
        let started = start_thread(move || {
            let _ = serve(&shared, &client, &events);
            let _ = client.stream.shutdown(Shutdown::Both);
            lock(&shared.clients).remove(&number);
        });
        if started.is_err() {
            lock(&net.clients).remove(&number);
        }
    }
}

/// For one more client.
fn make_room(net: &Net) -> bool {
    let mut all = lock(&net.clients);
    let clients = || all.iter().filter(|(_, c)| !c.is_node.load(Relaxed));
    if clients().count() < MAX_CLIENTS {
        return true;
    }
    let silent = clients()
        .map(|(number, client)| (client.silent_since.load(Relaxed), *number, client))
        .filter(|(since, _, client)| *since > 0 && client.unread.is_empty());
    let longest = silent.min_by_key(|(since, ..)| *since);
    let Some(number) = longest.map(|(_, number, _)| number) else {
        return false;
    };
    let client = all.remove(&number);
    let _ = client.map(|client| client.stream.shutdown(Shutdown::Both));
    true
}

fn serve(net: &Net, client: &Arc<Client>, events: &Sender<Event>) -> io::Result<()> {
    client.stream.set_nodelay(true)?;
    let mut stream = &client.stream;
    // A client or another node?
    let mut first = Vec::new();
    while first.len() < NODE.len() && NODE.starts_with(&first) {
        let mut buf = [0; NODE.len()];
        let got = stream.read(&mut buf[first.len()..])?;
        if got == 0 {
            return Ok(());
        }
        let from = first.len();
        first.extend_from_slice(&buf[from..from + got]);
    }
    if first == NODE {
        client.is_node.store(true, Relaxed);
        return serve_node(net, stream, events);
    }

    let writer = client.clone();
    start_thread(move || {
        let mut stream = &writer.stream;
        writer
            .unread
            .send(|answers| stream.write_all(answers).is_ok());
        // All was sent, or the client is gone. For the thread that reads, this is the end too.
        let _ = stream.shutdown(Shutdown::Both);
    })?;
    let done = serve_client(net, client, first, events);
    // It may have closed only its own direction, and still wait for the answers.
    client.unread.end();
    client.unread.wait_until_sent();
    done
}

fn serve_client(
    net: &Net,
    client: &Client,
    first: Vec<u8>,
    events: &Sender<Event>,
) -> io::Result<()> {
    let mut stream = &client.stream;
    let mut lines = Lines::default();
    lines.add(&first);
    let mut buf = vec![0; 64 << 10];
    loop {
        while let Some(work) = lines.work() {
            match work {
                client::Work::Wrong(why) => {
                    if !client.unread.wait_for_room() {
                        return Ok(());
                    }
                    client.unread.add(format!("error: {why}\n").into());
                }
                client::Work::Ops(mut ops) => {
                    while !ops.is_empty() {
                        if !client.unread.wait_for_room() {
                            return Ok(());
                        }
                        let mut answers = Vec::new();
                        let done = match ask(net, ops.clone(), events) {
                            Reply::Answers(done) => {
                                // At once as big as it gets, because it can be there for long.
                                answers.reserve_exact(done.iter().map(answer_len).sum());
                                done.iter().for_each(|one| add_answer(&mut answers, one));
                                done.len().clamp(1, ops.len())
                            }
                            _ => {
                                ops.iter().for_each(|_| answers.extend_from_slice(RETRY));
                                ops.len()
                            }
                        };
                        ops.drain(..done);
                        client.unread.add(answers);
                    }
                }
            }
        }
        client.silent_since.store(net.exactly_now(), Relaxed);
        let got = match stream.read(&mut buf) {
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            got => got?,
        };
        client.silent_since.store(0, Relaxed);
        if got == 0 {
            return Ok(());
        }
        lines.add(&buf[..got]);
    }
}

/// Waits until the member has an answer. If its disk hangs, it may have none for a long time. Then nobody
/// waits for it any more, and it leaves this question alone when it goes on.
fn ask(net: &Net, ops: Vec<Op>, events: &Sender<Event>) -> Reply {
    let (reply, answer) = mpsc::channel();
    let since = net.now();
    if events.send(Event::Ask { ops, since, reply }).is_err() {
        return Reply::Refused;
    }
    loop {
        match answer.recv_timeout(Duration::from_millis(200)) {
            Ok(reply) => return reply,
            Err(RecvTimeoutError::Disconnected) => return Reply::Unknown,
            Err(RecvTimeoutError::Timeout) => {}
        }
        let busy_since = net.busy_since.load(Relaxed);
        if busy_since > 0 && net.now() >= busy_since + HANGS_FOR_SURE {
            return Reply::Unknown;
        }
    }
}

/// Brings in what another node says, and sends dots back.
fn serve_node(net: &Net, mut stream: &TcpStream, events: &Sender<Event>) -> io::Result<()> {
    stream.set_read_timeout(Some(DEAD))?;
    stream.set_write_timeout(Some(DEAD))?;
    let mut reader = BufReader::with_capacity(64 << 10, stream);
    let (intro, check) = read_framed(&mut reader, &mut |_| {})?;
    let right = crc::update(crc::START, &intro) == check;
    let (&[from, to], list) = intro.split_first_chunk().ok_or(ErrorKind::InvalidData)?;
    let from = from as usize;
    if !right {
        return Err(ErrorKind::InvalidData.into());
    }
    let answer = if list != net.nodes.list.as_bytes() {
        OTHER_LIST
    } else if to as usize != net.nodes.me || from == net.nodes.me || from >= net.heard.len() {
        OTHER_PLACE
    } else {
        WELCOME
    };
    stream.write_all(&[answer])?;
    if answer != WELCOME {
        return Ok(());
    }
    let done = take_messages(net, from, stream, &mut reader, events);
    let _ = events.send(Event::LostFrom(from));
    done
}

fn take_messages(
    net: &Net,
    from: usize,
    mut stream: &TcpStream,
    reader: &mut impl BufRead,
    events: &Sender<Event>,
) -> io::Result<()> {
    let mut dot = Instant::now();
    loop {
        let (bytes, check) = read_framed(reader, &mut |len| {
            if len > 0 {
                net.heard[from].store(net.now(), Relaxed);
            }
            if dot.elapsed() >= DOTS {
                dot = Instant::now();
                // If this doesn't work, reading will soon fail too.
                let _ = stream.write_all(b".");
            }
        })?;
        if bytes.is_empty() || bytes == AT_WORK {
            continue;
        }
        let message = Message::from_bytes(&bytes, check).filter(|message| message.from == from);
        let message = message.ok_or(ErrorKind::InvalidData)?;
        if events.send(Event::Message(message, net.now())).is_err() {
            return Ok(());
        }
    }
}
