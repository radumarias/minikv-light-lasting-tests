//! A whole group of nodes in memory, with a network and a time of its own, every kind of trouble, and
//! clients that write down what they were told. At the end, [`History::check`] compares that with the
//! list on which the nodes agreed.

use std::collections::{BTreeMap, BTreeSet};

use minikv::error::Error;
use minikv::format::Time;
use minikv::node::journal::{What, NAME};
use minikv::node::member::{Limits, Member, Out};
use minikv::node::message::{frame, Answer, Body, Message, Op, Reply, FRAME};

use crate::{Dice, Sim, Trouble};

pub const LIST: [&str; 7] = ["a:1", "b:1", "c:1", "d:1", "e:1", "f:1", "g:1"];

struct Node {
    disk: Sim,
    member: Option<Member<Sim>>,
    /// Counts the starts, so that nobody hears what was meant for the one before.
    starts: usize,
    /// Its clock is something else than ours, and runs a bit faster or slower.
    clock_from: u64,
    clock_speed: u64,
    /// The clock that people see is so much ahead, in milliseconds.
    ahead: i64,
    said: Vec<String>,
    /// Each time it waits for the disk takes so long.
    disk_time: u64,
    /// It is at work with its disk: since when, until when, and what it says then.
    busy: (u64, u64),
    /// Did one write take too long then?
    hangs: bool,
    unsaid: Vec<(u64, Vec<Out>)>,
    /// When its way to the network is free again.
    way_free: u64,
}

/// The same as in the real program: one write takes so long.
const HANGS: u64 = 4000;
const HANGS_FOR_SURE: u64 = 4500;

struct Letter {
    /// Until `at`, parts of it arrive.
    from_time: u64,
    at: u64,
    /// Is it there, but the node has no time for it?
    came: Option<u64>,
    from: usize,
    to: usize,
    to_start: usize,
    bytes: Vec<u8>,
}

/// What a client asked, and what it heard. The moments are counted, so that no two are the same.
#[derive(Clone, Debug)]
pub struct Asked {
    pub ops: Vec<Op>,
    pub asked: u64,
    /// The time of day when it was asked, and when it was heard.
    pub times: (Time, Time),
    /// `None` if the node died first.
    pub heard: Option<(u64, Reply)>,
}

#[derive(Default)]
pub struct History {
    pub all: Vec<Asked>,
    /// The clocks of the nodes were never wrong by more milliseconds than this.
    pub wrong: u64,
    moment: u64,
}

pub struct Group {
    nodes: Vec<Node>,
    list: String,
    letters: Vec<Letter>,
    /// Nothing goes from the first to the second.
    cut: Vec<Vec<bool>>,
    /// The ways that work, from the first to the second, and which starts of the two they belong to.
    ways: Vec<Vec<Option<(usize, usize)>>>,
    pub now: u64,
    dice: Dice,
    /// Who waits for which answer: node, start and number give the place in the history.
    waiting: BTreeMap<(usize, usize, u64), usize>,
    pub history: History,
    /// The term of each entry that any node took for settled.
    settled: Vec<u64>,
    /// Letters can take up to so many milliseconds.
    pub slow: usize,
    /// Now and then a connection breaks, or a letter comes twice or takes much longer.
    pub rough: bool,
    /// The nodes send as little as they can at once.
    pub small: bool,
    pub limits: Option<Limits>,
    /// How many bytes of big letters a node can send in a millisecond.
    pub rate: Option<u64>,
}

#[derive(Clone, Debug)]
pub enum GroupAct {
    Run(u16),
    /// To this node: writes or gets of a few keys.
    Ask {
        node: usize,
        ops: Vec<(u8, u8)>,
    },
    /// The program is killed, or the power goes too.
    Stop {
        node: usize,
        power: bool,
    },
    Start(usize),
    /// Wants to be the leader, whatever the others think of that.
    Stand(usize),
    /// The way from one to the other is cut, or works again.
    Way {
        from: usize,
        to: usize,
        works: bool,
    },
    /// This node hears nobody and nobody hears it.
    Alone(usize),
    AllWays,
    /// After so many steps on the disk something happens. Then the power fails, or not.
    Trouble {
        node: usize,
        after: usize,
        what: Trouble,
        part: usize,
        power: bool,
    },
    /// Somebody sets the clock of this node: so many milliseconds ahead.
    Clock {
        node: usize,
        ahead: i16,
    },
    /// Each write to the disk takes so long now.
    Disk {
        node: usize,
        time: u16,
    },
    /// The folder is lost, and the node starts with an empty one, while all the others are there.
    Lose(usize),
}

impl Group {
    pub fn new(nodes: usize, seed: u64) -> Group {
        let mut dice = Dice::new(seed);
        let nodes = (0..nodes).map(|_| Node {
            disk: Sim::default(),
            member: None,
            starts: 0,
            clock_from: dice.below(1_000_000) as u64 + 1,
            clock_speed: 980 + dice.below(41) as u64,
            ahead: 0,
            said: Vec::new(),
            disk_time: 0,
            busy: (0, 0),
            hangs: false,
            unsaid: Vec::new(),
            way_free: 0,
        });
        let nodes: Vec<Node> = nodes.collect();
        let count = nodes.len();
        Group {
            nodes,
            list: LIST[..count].join(","),
            letters: Vec::new(),
            cut: vec![vec![false; count]; count],
            ways: vec![vec![None; count]; count],
            now: 0,
            dice,
            waiting: BTreeMap::new(),
            history: History::default(),
            settled: Vec::new(),
            slow: 5,
            rough: false,
            small: false,
            limits: None,
            rate: None,
        }
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn disk(&self, node: usize) -> &Sim {
        &self.nodes[node].disk
    }

    pub fn member(&self, node: usize) -> Option<&Member<Sim>> {
        self.nodes[node].member.as_ref()
    }

    pub fn runs(&self, node: usize) -> bool {
        self.nodes[node].member.is_some()
    }

    pub fn said(&self, node: usize) -> &[String] {
        &self.nodes[node].said
    }

    pub fn leader(&self) -> Option<usize> {
        let leads = |n: &usize| self.member(*n).is_some_and(Member::is_leader);
        let term = |n: &usize| self.member(*n).unwrap().journal().promise().term;
        (0..self.len()).filter(leads).max_by_key(term)
    }

    fn clock(&self, node: usize) -> u64 {
        let node = &self.nodes[node];
        node.clock_from + self.now * node.clock_speed / 1000
    }

    /// The right time of day.
    pub fn time(&self) -> Time {
        1_000_000_000 + self.now
    }

    /// From now on, the clock of this node is wrong by so many milliseconds.
    pub fn set_clock(&mut self, node: usize, ahead: i64) {
        self.nodes[node].ahead = ahead;
        self.history.wrong = self.history.wrong.max(ahead.unsigned_abs());
    }

    pub fn start(&mut self, node: usize) {
        if self.runs(node) {
            return;
        }
        let seed = (self.dice.below(usize::MAX) as u64) ^ ((node as u64) << 32);
        self.nodes[node].clock_from = self.dice.below(1_000_000) as u64 + 1;
        let now = self.clock(node);
        let disk = self.nodes[node].disk.clone();
        self.nodes[node].starts += 1;
        match Member::open(disk, node, &self.list, seed, now) {
            Ok(mut member) => {
                if self.small {
                    member.limits = Limits {
                        append: 1,
                        unsettled: 1,
                        big: 0,
                        forward: 1,
                        keys: 0,
                    };
                }
                if let Some(limits) = self.limits {
                    member.limits = limits;
                }
                self.nodes[node].member = Some(member);
            }
            Err(e) => return self.died(node, e),
        }
        self.links();
    }

    pub fn start_all(&mut self) {
        (0..self.len()).for_each(|node| self.start(node));
    }

    fn died(&mut self, node: usize, e: Error) {
        let disk = &self.nodes[node].disk;
        assert!(
            matches!(e, Error::Io(..)) && (disk.had_trouble() || disk.is_stopped()),
            "node {node} ended without a reason: {e}"
        );
        self.stop(node, false);
    }

    pub fn stop(&mut self, node: usize, power: bool) {
        let this = &mut self.nodes[node];
        this.member = None;
        this.unsaid.clear();
        (this.busy, this.hangs) = ((0, 0), false);
        if power {
            this.disk.power_cut(&mut self.dice);
        } else {
            this.disk.restart();
        }
        self.waiting.retain(|(at, ..), _| *at != node);
        self.links();
    }

    pub fn set_way(&mut self, from: usize, to: usize, works: bool) {
        self.cut[from][to] = !works;
        self.links();
    }

    pub fn alone(&mut self, node: usize) {
        for other in 0..self.len() {
            self.cut[node][other] = true;
            self.cut[other][node] = true;
        }
        self.links();
    }

    pub fn all_ways(&mut self) {
        self.cut = vec![vec![false; self.len()]; self.len()];
        self.links();
    }

    /// For a test that has two groups.
    pub fn forget_settled(&mut self) {
        self.settled.clear();
    }

    pub fn set_disk_time(&mut self, node: usize, milliseconds: u64) {
        self.nodes[node].disk_time = milliseconds;
    }

    /// All disks are quick again, and what they had to do is done.
    fn quick_disks(&mut self) {
        self.nodes.iter_mut().for_each(|node| node.disk_time = 0);
        let busy = self.nodes.iter().map(|node| node.busy.1).max();
        while self.now < busy.unwrap_or(0) {
            self.run(20);
        }
    }

    /// What is on its way never arrives.
    pub fn drop_letters(&mut self) {
        self.letters.clear();
    }

    fn links(&mut self) {
        for from in 0..self.len() {
            for to in 0..self.len() {
                // A connection needs both directions.
                let cut = self.cut[from][to] || self.cut[to][from] || from == to;
                let works = self.runs(from) && self.runs(to) && !cut;
                let new = works.then_some((self.nodes[from].starts, self.nodes[to].starts));
                let old = std::mem::replace(&mut self.ways[from][to], new);
                if old != new && old.is_some() {
                    self.tell_broken(from, to);
                }
                if let (true, Some(member)) = (old != new && works, &mut self.nodes[from].member) {
                    member.link(to, true);
                }
            }
        }
    }

    /// Both ends notice when a connection breaks.
    fn tell_broken(&mut self, from: usize, to: usize) {
        if let Some(member) = &mut self.nodes[from].member {
            member.link(to, false);
        }
        if let Some(member) = &mut self.nodes[to].member {
            member.lost_from(from);
        }
    }

    /// The folder is gone. The next start finds an empty one.
    pub fn lose(&mut self, node: usize) {
        self.stop(node, true);
        self.nodes[node].disk = Sim::default();
    }

    /// Clients that each ask one line at a time, and go to the next node after a `retry`. `line` says what
    /// a client asks, from its number and how often it has asked. The longest time that one of them had to
    /// do without a real answer.
    pub fn longest_wait(
        &mut self,
        clients: usize,
        time: u64,
        line: impl Fn(usize, usize) -> Op,
    ) -> u64 {
        struct Client {
            node: usize,
            asked: usize,
            place: usize,
            since: u64,
        }
        let mut longest = 0;
        let new = |k| Client {
            node: k % self.len(),
            asked: 0,
            place: usize::MAX,
            since: self.now,
        };
        let mut clients: Vec<Client> = (0..clients).map(new).collect();
        let end = self.now + time;
        while self.now < end {
            for (k, client) in clients.iter_mut().enumerate() {
                if client.place != usize::MAX {
                    match self.heard(client.place) {
                        // It can't connect to a node that is off, and goes on.
                        None if !self.runs(client.node) => {
                            client.node = (client.node + 1) % self.len();
                        }
                        None => continue,
                        Some(Reply::Answers(_)) => client.since = self.now,
                        Some(_) => client.node = (client.node + 1) % self.len(),
                    }
                }
                client.asked += 1;
                client.place = self.ask(client.node, vec![line(k, client.asked)]);
            }
            self.run(1);
            let waits = clients.iter().map(|client| self.now - client.since);
            longest = longest.max(waits.max().unwrap_or(0));
        }
        longest
    }

    /// Runs until it is so, but not for ever.
    pub fn run_until(&mut self, done: impl Fn(&Group) -> bool) {
        let end = self.now + 10_000;
        while !done(self) {
            assert!(self.now < end, "it doesn't happen");
            self.run(1);
        }
    }

    pub fn ask(&mut self, node: usize, ops: Vec<Op>) -> usize {
        let place = self.history.all.len();
        self.history.moment += 1;
        self.history.all.push(Asked {
            ops: ops.clone(),
            asked: self.history.moment,
            times: (self.time(), Time::MAX),
            heard: None,
        });
        let now = self.clock(node);
        let this = &mut self.nodes[node];
        if let Some(member) = &mut this.member {
            member.ask(place as u64, ops, now);
            self.waiting
                .insert((node, this.starts, place as u64), place);
        }
        place
    }

    pub fn heard(&self, place: usize) -> Option<&Reply> {
        let heard = self.history.all[place].heard.as_ref();
        heard.map(|(_, reply)| reply)
    }

    /// Asks until there is another answer than `retry`, one node after the other, for 10 seconds.
    pub fn insist(&mut self, nodes: &[usize], ops: Vec<Op>) -> Vec<Answer> {
        let end = self.now + 10_000;
        for node in nodes.iter().cycle() {
            let place = self.ask(*node, ops.clone());
            while self.heard(place).is_none() && self.now < end && self.runs(*node) {
                self.run(10);
            }
            if let Some(Reply::Answers(answers)) = self.heard(place) {
                return answers.clone();
            }
            assert!(self.now < end, "only retry for 10 seconds");
            self.run(10);
        }
        unreachable!("there is a node")
    }

    pub fn run(&mut self, milliseconds: u64) {
        let end = self.now + milliseconds;
        while self.now < end {
            self.now += 1 + self.dice.below(20) as u64;
            // What arrives now, in any order for each node.
            let now = self.now;
            let (mut there, later) = std::mem::take(&mut self.letters)
                .into_iter()
                .partition::<Vec<_>, _>(|letter| letter.at <= now);
            self.letters = later;
            there.sort_by_key(|letter| letter.at);
            for node in 0..self.len() {
                self.step(node, &there);
            }
        }
    }

    /// One step of a node, with those of these letters that are for it.
    fn step(&mut self, node: usize, there: &[Letter]) {
        let (now, clock) = (self.now, self.clock(node));
        let Node {
            clock_from,
            clock_speed,
            ..
        } = self.nodes[node];
        let ready = self.nodes[node]
            .unsaid
            .iter()
            .take_while(|(at, _)| *at <= now);
        let ready = ready.count();
        let ready: Vec<_> = self.nodes[node].unsaid.drain(..ready).collect();
        for (_, out) in ready {
            self.carry(node, out);
        }
        let starts = self.nodes[node].starts;
        let mine = there
            .iter()
            .filter(|l| l.to == node && l.to_start == starts);
        if now < self.nodes[node].busy.1 {
            if now >= self.nodes[node].busy.0 + HANGS_FOR_SURE && self.nodes[node].hangs {
                self.no_answer(node);
            }
            // They wait until it has time.
            let at = self.nodes[node].busy.1;
            self.letters.extend(mine.map(|l| Letter {
                at,
                came: l.came.or(Some(l.at)),
                bytes: l.bytes.clone(),
                ..*l
            }));
            return;
        }
        // Also a part of a letter is a sign of life, and so is a node that is at work, for a while.
        let busy = |n: usize| {
            let (since, until) = self.nodes[n].busy;
            now < until && now < since + 3000 && self.ways[n][node].is_some()
        };
        let mut heard: Vec<usize> = (0..self.len()).filter(|n| busy(*n)).collect();
        let coming = self
            .letters
            .iter()
            .filter(|l| l.to == node && l.to_start == starts);
        heard.extend(coming.filter(|l| l.from_time <= now).map(|l| l.from));
        let wall = self.time().saturating_add_signed(self.nodes[node].ahead);
        self.nodes[node].disk.set_clock(wall);
        let syncs = self.nodes[node].disk.syncs();
        let hung = std::mem::take(&mut self.nodes[node].hangs);
        self.nodes[node].busy = (0, 0);
        let Some(member) = &mut self.nodes[node].member else {
            return;
        };
        if hung {
            member.too_late_for(clock);
        }
        let mut done = Ok(());
        for letter in mine {
            let (start, bytes) = letter.bytes.split_first_chunk::<FRAME>().unwrap();
            let (len, check) = frame(*start);
            assert_eq!(len, bytes.len());
            let message = Message::from_bytes(bytes, check).expect("its own bytes");
            let came = clock_from + letter.came.unwrap_or(letter.at) * clock_speed / 1000;
            done = done.and_then(|()| member.message(clock, came, message));
        }
        heard.into_iter().for_each(|from| member.heard(clock, from));
        done = done
            .and_then(|()| member.tick(clock))
            .and_then(|()| member.round(clock));
        if done.is_ok() {
            // This is on its way before the rest is done.
            let out = member.take_out();
            self.say(node, syncs, out);
            done = self.nodes[node].member.as_mut().unwrap().save(clock);
        }
        let member = self.nodes[node].member.as_mut().unwrap();
        // What it had to say before the trouble is right, but may still be inside.
        let out = match done {
            Ok(()) => member.take_out(),
            Err(_) if self.dice.below(2) == 0 => member.take_out(),
            Err(_) => Vec::new(),
        };
        self.say(node, syncs, out);
        let this = &mut self.nodes[node];
        let busy = (this.disk.syncs() - syncs) as u64 * this.disk_time;
        this.hangs = busy > 0 && 2 * this.disk_time >= HANGS;
        this.busy = if busy > 0 { (now, now + busy) } else { (0, 0) };
        match done {
            Ok(()) => self.check_settled(node),
            Err(e) => self.died(node, e),
        }
    }

    /// The real program gives this answer to its clients when the disk hangs.
    fn no_answer(&mut self, node: usize) {
        for (_, place) in self.waiting.extract_if(.., |(n, ..), _| *n == node) {
            self.history.moment += 1;
            self.history.all[place].times.1 = 1_000_000_000 + self.now;
            self.history.all[place].heard = Some((self.history.moment, Reply::Unknown));
        }
    }

    /// After as much work with the disk as since `syncs`.
    fn say(&mut self, node: usize, syncs: usize, out: Vec<Out>) {
        let this = &mut self.nodes[node];
        match (this.disk.syncs() - syncs) as u64 * this.disk_time {
            0 => self.carry(node, out),
            time => this.unsaid.push((self.now + time, out)),
        }
    }

    /// What is settled once is the same for everybody and for ever, also if nobody was told.
    fn check_settled(&mut self, node: usize) {
        let journal = self.nodes[node].member.as_ref().unwrap().journal();
        let all = journal.settled() as usize;
        // The terms never go back, so the last one of the common ones stands for those in front of it.
        for index in all.min(self.settled.len())..=all {
            let term = journal.term_at(index as u64).unwrap();
            match self.settled.get(index.wrapping_sub(1)) {
                _ if index == 0 => {}
                Some(settled) => assert_eq!(term, *settled, "node {node}, entry {index}"),
                None => self.settled.push(term),
            }
        }
    }

    fn carry(&mut self, from: usize, out: Vec<Out>) {
        for out in out {
            match out {
                Out::Say(what) => self.nodes[from].said.push(what),
                Out::Answer(number, reply) => {
                    let key = (from, self.nodes[from].starts, number);
                    let Some(place) = self.waiting.remove(&key) else {
                        assert!(self.history.all[number as usize].heard.is_some());
                        continue;
                    };
                    self.history.moment += 1;
                    let time = self.time();
                    let asked = &mut self.history.all[place];
                    asked.times.1 = time;
                    if let Reply::Answers(answers) = &reply {
                        let writes = !asked.ops[0].is_get();
                        assert!(!writes || answers.len() == asked.ops.len());
                    }
                    asked.heard = Some((self.history.moment, reply));
                }
                Out::Send(to, message) => {
                    if self.cut[from][to] || self.cut[to][from] || !self.runs(to) {
                        continue;
                    }
                    // What is on its way comes also when the way is cut or the sender died, sooner or
                    // later. Only what would do something twice comes once at most.
                    let once = matches!(message.body, Body::Forward { .. } | Body::Done { .. });
                    let twice = self.rough && !once && self.dice.below(50) == 0;
                    let copies = 1 + twice as usize;
                    for _ in 0..copies {
                        let mut time = self.dice.below(self.slow + 1);
                        if self.rough && self.dice.below(100) == 0 {
                            time += self.dice.below(4000);
                        }
                        let bytes = message.to_bytes();
                        let mut from_time = self.now + time as u64;
                        let mut at = from_time;
                        if let (Some(rate), true) = (self.rate, bytes.len() > 4096) {
                            // The big ones go one after the other.
                            let way_free = &mut self.nodes[from].way_free;
                            from_time = from_time.max(*way_free);
                            *way_free = from_time + bytes.len() as u64 / rate;
                            at = *way_free;
                        }
                        self.letters.push(Letter {
                            from_time,
                            at,
                            came: None,
                            from,
                            to,
                            to_start: self.nodes[to].starts,
                            bytes,
                        });
                    }
                }
            }
        }
        // Sometimes a connection breaks. What was on it arrives or not.
        let to = self.dice.below(self.len());
        if self.rough && self.dice.below(300) == 0 && self.ways[from][to].is_some() {
            let mut letters = std::mem::take(&mut self.letters);
            letters.retain(|l| (l.from, l.to) != (from, to) || self.dice.below(2) == 0);
            self.letters = letters;
            self.tell_broken(from, to);
            if let Some(member) = &mut self.nodes[from].member {
                member.link(to, true);
            }
        }
    }

    pub fn act(&mut self, act: &GroupAct) {
        let count = self.len();
        match act {
            GroupAct::Run(time) => self.run(*time as u64),
            GroupAct::Ask { node, ops } => {
                let gets = ops.first().is_some_and(|(_, what)| *what >= 6);
                let mut asked: Vec<Op> = Vec::new();
                for (i, (key, what)) in ops.iter().enumerate() {
                    let key = vec![b'a' + key % 3];
                    // Each value is there only once.
                    let new = format!("{}.{i}", self.history.all.len()).into();
                    asked.push(match what {
                        _ if gets => Op::Get(key),
                        0 => Op::Del(key),
                        1 => Op::Put(key, new, None),
                        2 | 3 => Op::Put(key, new, Some(1 + self.history.all.len() as u64 % 4)),
                        _ => {
                            // What somebody heard last, or what was asked last and may not be there yet.
                            let before = asked.iter().rev().find_map(|op| new_value(op, &key));
                            let old = match what % 2 {
                                0 => self.history.newest(&key, true),
                                _ => before.or_else(|| self.history.newest(&key, false)),
                            };
                            Op::Swap(key, old.unwrap_or_default(), new)
                        }
                    });
                }
                let ops = asked;
                if !ops.is_empty() {
                    self.ask(node % count, ops);
                }
            }
            GroupAct::Stop { node, power } => {
                if self.runs(node % count) {
                    self.stop(node % count, *power);
                }
            }
            GroupAct::Start(node) => self.start(node % count),
            GroupAct::Stand(node) => {
                let node = node % count;
                let clock = self.clock(node);
                if let Some(member) = &mut self.nodes[node].member {
                    if let Err(e) = member.stand_now(clock) {
                        self.died(node, e);
                    }
                }
            }
            GroupAct::Disk { node, time } => self.set_disk_time(node % count, *time as u64),
            GroupAct::Clock { node, ahead } => self.set_clock(node % count, *ahead as i64),
            GroupAct::Way { from, to, works } => self.set_way(from % count, to % count, *works),
            GroupAct::Alone(node) => self.alone(node % count),
            GroupAct::AllWays => self.all_ways(),
            GroupAct::Trouble {
                node,
                after,
                what,
                part,
                power,
            } => {
                let node = node % count;
                if self.runs(node) {
                    self.nodes[node].disk.trouble(*after, *what, *part);
                    self.run(300);
                    if !self.runs(node) && *power {
                        self.nodes[node].disk.power_cut(&mut self.dice);
                    }
                }
            }
            GroupAct::Lose(node) => {
                self.quick_disks();
                let node = node % count;
                let others: Vec<usize> = (0..count).filter(|n| *n != node).collect();
                // The others have to be there, and none of them may still miss what it lost itself.
                let there = |n: &usize| self.member(*n).is_some_and(Member::has_all);
                let quiet = self.cut.iter().flatten().all(|cut| !cut);
                if count > 1 && quiet && others.iter().all(there) {
                    others.iter().for_each(|n| self.nodes[*n].disk.restart());
                    self.lose(node);
                    self.start(node);
                    let end = self.now + 10_000;
                    while !self.member(node).is_some_and(Member::is_sure) {
                        assert!(self.now < end, "it doesn't take part again");
                        self.run(20);
                    }
                }
            }
        }
    }

    /// All trouble is over. Everything works again within 10 seconds, all nodes agree, and all answers fit
    /// what they agreed on.
    pub fn check(mut self) -> Vec<Change> {
        self.quick_disks();
        self.all_ways();
        (self.slow, self.rough) = (20, false);
        for node in 0..self.len() {
            self.nodes[node].disk.restart();
            self.start(node);
        }
        self.insist(&[0], vec![Op::Get(b"a".to_vec())]);
        // Every line has its answer now, and nothing old is on its way.
        self.run(12_000);
        assert!(
            self.waiting.is_empty(),
            "somebody waits for an answer for ever"
        );
        let end = self.now + 20_000;
        let agreed = |group: &Group| {
            let journals = || {
                group
                    .nodes
                    .iter()
                    .map(|n| n.member.as_ref().unwrap().journal())
            };
            let last = journals().next().unwrap().last();
            // And all of it is on the disks too, but after a slow time not at once.
            journals()
                .all(|j| j.last() == last && j.settled() == last.index && !j.settled_is_news())
        };
        while !agreed(&self) {
            assert!(
                self.now < end + 20_000,
                "they don't agree, or it is never saved"
            );
            self.run(50);
        }
        let writes = |node: &Node| {
            let entries = node.member.as_ref().unwrap().journal();
            let entries = entries.entries(1, usize::MAX).unwrap().into_iter();
            entries
                .filter_map(|entry| match entry.what {
                    What::Start(_) => None,
                    What::Put(key, value, until) => Some(Change {
                        key,
                        value: Some(value),
                        until,
                    }),
                    What::Del(key) => Some(Change {
                        key,
                        value: None,
                        until: None,
                    }),
                })
                .collect::<Vec<_>>()
        };
        let list = writes(&self.nodes[0]);
        let mut pairs = BTreeMap::new();
        for Change { key, value, .. } in &list {
            match value {
                Some(value) => pairs.insert(key.clone(), value.clone()),
                None => pairs.remove(key),
            };
        }
        for (i, node) in self.nodes.iter().enumerate() {
            assert!(writes(node) == list, "node {i} has another list");
            let journal = node.member.as_ref().unwrap().journal();
            assert_eq!(journal.pairs().unwrap(), pairs, "node {i}");
            // `get` and `scan` show the same, but go by the clock.
            node.disk.set_clock(0);
            assert_eq!(crate::list(&node.disk).unwrap(), pairs, "node {i}, stopped");
            let mut stay = pairs.clone();
            for Change { key, until, .. } in &list {
                // Only the last one of each key counts.
                match until {
                    Some(_) => stay.remove(key),
                    None => pairs
                        .get(key)
                        .and_then(|value| stay.insert(key.clone(), value.clone())),
                };
            }
            node.disk.set_clock(Time::MAX);
            assert_eq!(crate::list(&node.disk).unwrap(), stay, "node {i}, later");
            let file = node.disk.read(minikv::node::journal::FILE).unwrap();
            assert_eq!(file[..NAME.len()], NAME[..]);
        }
        self.history.check(&list);
        list
    }
}

/// What this key is after the op, if that is said there.
fn new_value(op: &Op, key: &[u8]) -> Option<Vec<u8>> {
    match op {
        Op::Put(there, value, _) | Op::Swap(there, _, value) if there == key => Some(value.clone()),
        _ => None,
    }
}

/// One write in the list on which the nodes agreed. No value: the key goes away.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub key: Vec<u8>,
    pub value: Option<Vec<u8>>,
    pub until: Option<Time>,
}

impl History {
    /// The value of this key in the last line that says one: only in one that was answered, or in any.
    fn newest(&self, key: &[u8], heard: bool) -> Option<Vec<u8>> {
        self.all.iter().rev().find_map(|asked| {
            let answers = match &asked.heard {
                Some((_, Reply::Answers(answers))) => &answers[..],
                _ if heard => return None,
                _ => &[],
            };
            let ops = asked.ops.iter().enumerate().rev();
            let mut values = ops.filter_map(|(i, op)| match (op, answers.get(i)) {
                (Op::Get(there), Some(Answer::Value(value))) if there == key => Some(value.clone()),
                (_, Some(Answer::No)) => None,
                (op, _) => new_value(op, key),
            });
            values.next()
        })
    }

    /// Do all answers fit this one order of all writes?
    pub fn check(&self, list: &[Change]) {
        // Where in the list is each write? Its value says that if it was asked only once. Otherwise only
        // the answer does.
        let mut times: BTreeMap<&[u8], usize> = BTreeMap::new();
        for op in self.all.iter().flat_map(|asked| &asked.ops) {
            if let Op::Put(_, value, _) | Op::Swap(_, _, value) = op {
                *times.entry(value).or_default() += 1;
            }
        }
        let mut places: BTreeMap<&[u8], usize> = BTreeMap::new();
        for (i, Change { value, .. }) in list.iter().enumerate() {
            if let Some(value) = value.as_ref().filter(|value| times[&value[..]] == 1) {
                assert!(places.insert(value, i + 1).is_none(), "done twice");
            }
        }
        // The places that change each key, and what it is from then on.
        type Places<'l> = Vec<(usize, Option<&'l [u8]>)>;
        let mut changes: BTreeMap<&[u8], Places<'_>> = BTreeMap::new();
        for (i, Change { key, value, .. }) in list.iter().enumerate() {
            let changes = changes.entry(key).or_default();
            changes.push((i + 1, value.as_deref()));
        }
        let changes = |key: &[u8]| changes.get(key).map_or(&[][..], |changes| changes);
        let value_at = |key: &[u8], place: usize| {
            let until = changes(key).iter().take_while(|(at, _)| *at <= place);
            until.last().and_then(|(_, value)| *value)
        };
        // Nobody but the leader takes away a key that nobody asked it for, and only one that has to end.
        let mut asked_for: BTreeSet<usize> = BTreeSet::new();
        let mut unsure: BTreeMap<&[u8], usize> = BTreeMap::new();
        for asked in &self.all {
            for (i, op) in asked.ops.iter().enumerate() {
                match (op, &asked.heard) {
                    (Op::Del(_), Some((_, Reply::Answers(answers)))) => {
                        if let Answer::Ok(number) = answers[i] {
                            asked_for.insert(number as usize);
                        }
                    }
                    (Op::Del(key), _) => *unsure.entry(key).or_default() += 1,
                    _ => {}
                }
            }
        }
        // The keys that were taken away because of their end: at this place, and what the end was.
        let mut ended: BTreeMap<usize, Time> = BTreeMap::new();
        let mut until: BTreeMap<&[u8], Time> = BTreeMap::new();
        for (i, change) in list.iter().enumerate() {
            let before = until.remove(&change.key[..]);
            if let Some(time) = change.until {
                until.insert(&change.key, time);
            }
            if change.value.is_none() && !asked_for.contains(&(i + 1)) {
                match (unsure.get_mut(&change.key[..]), before) {
                    (Some(1..), Some(_)) => {}
                    (Some(unsure @ 1..), None) => *unsure -= 1,
                    (_, Some(time)) => drop(ended.insert(i + 1, time)),
                    (_, None) => panic!("{change:?} at {}: nobody wanted that", i + 1),
                }
            }
        }
        // Can this be shown at this place, going by the time? The clocks may be a bit wrong.
        let wrong = self.wrong;
        let in_time = |key: &[u8], place: usize, asked: &Asked| {
            let (from, to) = asked.times;
            let last = changes(key).iter().rev().find(|(at, _)| *at <= place);
            last.is_none_or(|(at, _)| {
                let too_late = list[at - 1]
                    .until
                    .is_some_and(|until| from >= until + wrong);
                let end = ended.get(at);
                let too_early = end.is_some_and(|until| to.saturating_add(wrong) < *until);
                !too_late && !too_early
            })
        };
        // For each write: when it was asked and heard of, and its place.
        let mut writes = Vec::new();
        for asked in self.all.iter().filter(|asked| !asked.ops[0].is_get()) {
            let heard = asked.heard.as_ref();
            for (i, op) in asked.ops.iter().enumerate() {
                let mut place = match op {
                    Op::Put(_, value, _) | Op::Swap(_, _, value) => places.get(&value[..]).copied(),
                    _ => None,
                };
                if let Some((_, Reply::Answers(answers))) = heard {
                    match (op, &answers[i]) {
                        (_, Answer::Ok(number)) => {
                            let expected = match op {
                                Op::Put(key, value, _) | Op::Swap(key, _, value) => {
                                    (key, Some(value))
                                }
                                Op::Del(key) | Op::Get(key) => (key, None),
                            };
                            let number = *number as usize;
                            let Change { key, value, .. } = &list[number - 1];
                            assert_eq!((key, value.as_ref()), expected, "ok {number}");
                            place = Some(number);
                        }
                        (Op::Swap(..), Answer::No) => assert_eq!(place, None, "{op:?} was a no"),
                        (_, answer) => panic!("{op:?} got {answer:?}"),
                    }
                }
                if let (Op::Swap(key, old, _), Some(place)) = (op, place) {
                    // Also if nobody heard of it.
                    assert_eq!(
                        value_at(key, place - 1),
                        Some(&old[..]),
                        "{op:?} at {place}"
                    );
                    assert!(in_time(key, place - 1, asked), "wrong time: {asked:?}");
                }
                if let Some(place) = place {
                    match (op, list[place - 1].until) {
                        (Op::Put(_, _, Some(seconds)), Some(until)) => {
                            let start = until - seconds * 1000;
                            // After a `retry` it may still be carried out, as long as nothing was asked since.
                            let to = match heard {
                                Some((_, Reply::Answers(_))) => asked.times.1,
                                _ => Time::MAX,
                            };
                            let fits =
                                asked.times.0 <= start + wrong && start <= to.saturating_add(wrong);
                            assert!(fits, "{until}: {asked:?}");
                        }
                        (Op::Put(_, _, Some(_)), None) => panic!("no end: {asked:?}"),
                        (_, until) => assert_eq!(until, None, "{asked:?}"),
                    }
                }
                if let Some((_, Reply::Refused)) = heard {
                    assert_eq!(place, None, "{op:?} was refused");
                }
                if let Some(place) = place {
                    let heard = heard.map_or(u64::MAX, |(heard, _)| *heard);
                    writes.push((asked.asked, heard, place));
                }
            }
        }
        // Whatever was asked after somebody heard of a write comes behind it. Also after `retry`.
        let mut by_asked = writes.clone();
        by_asked.sort_unstable();
        let mut by_heard: Vec<_> = writes
            .iter()
            .map(|(_, heard, place)| (*heard, *place))
            .collect();
        by_heard.sort_unstable();
        let (mut next, mut highest) = (0, 0);
        for (asked, _, place) in &by_asked {
            while next < by_heard.len() && by_heard[next].0 < *asked {
                highest = highest.max(by_heard[next].1);
                next += 1;
            }
            assert!(
                *place > highest,
                "write {place} came late, behind {highest}"
            );
        }
        // Each `get` shows the list up to some place: not in front of what was known when it was asked,
        // and not behind what was only asked after its answer. `known`: when, and up to which place.
        let answered = |a: &&Asked| matches!(a.heard, Some((_, Reply::Answers(_))));
        let oks = self.all.iter().filter(answered);
        let oks = oks.filter(|a| !a.ops[0].is_get());
        // Whoever got `retry` looks with `get` whether it was done. If it was, that has to be seen then.
        let retry = |a: &&Asked| matches!(a.heard, Some((_, Reply::Unknown)));
        let retries = self.all.iter().filter(retry);
        let retries: Vec<u64> = retries.map(|a| a.asked).collect();
        let unsure = writes.iter().filter(|(asked, ..)| retries.contains(asked));
        let mut known: Vec<(u64, usize)> =
            unsure.map(|(_, heard, place)| (*heard, *place)).collect();
        for asked in oks {
            if let Some((heard, Reply::Answers(answers))) = &asked.heard {
                for answer in answers {
                    if let Answer::Ok(number) = answer {
                        known.push((*heard, *number as usize));
                    }
                }
            }
        }
        for get in &self.all {
            let Some((heard, Reply::Answers(answers))) = &get.heard else {
                continue;
            };
            if !get.ops[0].is_get() && !answers.contains(&Answer::No) {
                continue;
            }
            let before = known.iter().filter(|(at, _)| *at < get.asked);
            let from = before.map(|(_, place)| *place).max().unwrap_or(0);
            let after = writes.iter().filter(|(asked, ..)| asked > heard);
            let to = after.map(|(.., place)| *place).min().unwrap_or(usize::MAX);
            let to = to.min(list.len() + 1);
            if !get.ops[0].is_get() {
                // At the place of each `no` the value was another one, and the lines keep their order.
                let mut from = from;
                for (i, (op, answer)) in get.ops.iter().zip(answers).enumerate() {
                    match (op, answer) {
                        (_, Answer::Ok(number)) => from = from.max(*number as usize),
                        (Op::Swap(key, old, _), _) => {
                            let next = answers[i..].iter().find_map(|answer| match answer {
                                Answer::Ok(number) => Some(*number as usize),
                                _ => None,
                            });
                            let to = to.min(next.unwrap_or(usize::MAX));
                            let old = Some(&old[..]);
                            let later = changes(key).iter().map(|(at, _)| *at);
                            let mut places = [from].into_iter().chain(later);
                            let fits = |place: &usize| {
                                let other = value_at(key, *place) != old;
                                *place >= from && other && in_time(key, *place, get)
                            };
                            let place = places.find(fits).filter(|place| *place < to);
                            from = place.unwrap_or_else(|| {
                                panic!("{op:?} got no, but nobody was faster: {get:?}")
                            });
                        }
                        _ => unreachable!("checked above"),
                    }
                }
                known.push((*heard, from));
                continue;
            }
            let mut there: BTreeMap<&[u8], &[u8]> = BTreeMap::new();
            let mut change = |place: usize| {
                let Change { key, value, .. } = &list[place - 1];
                match value {
                    Some(value) => there.insert(key, value),
                    None => there.remove(&key[..]),
                };
                there.clone()
            };
            let mut now = BTreeMap::new();
            for place in 1..=from {
                now = change(place);
            }
            let mut place = from;
            let fits = |there: &BTreeMap<&[u8], &[u8]>, place: usize| {
                get.ops.iter().zip(answers).all(|(op, answer)| {
                    let (Op::Get(key) | Op::Del(key) | Op::Put(key, ..) | Op::Swap(key, ..)) = op;
                    in_time(key, place, get)
                        && match answer {
                            Answer::Value(value) => there.get(&key[..]) == Some(&&value[..]),
                            Answer::Missing => !there.contains_key(&key[..]),
                            Answer::Ok(_) | Answer::No => false,
                        }
                })
            };
            while !fits(&now, place) {
                place += 1;
                assert!(place < to, "{get:?} doesn't fit places {from} to {to}");
                now = change(place);
            }
            known.push((*heard, place));
        }
    }
}
