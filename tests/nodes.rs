//! Groups of the real program, over real connections, the way the user's scripts use them.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering::SeqCst};
use std::sync::Mutex;
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

const PROGRAM: &str = env!("CARGO_BIN_EXE_minikv");
const TEN_SECONDS: Duration = Duration::from_secs(10);

struct Group {
    temp: tempfile::TempDir,
    addresses: Vec<String>,
    running: Vec<Option<Child>>,
}

/// Each group has addresses of its own on this computer, so tests can run side by side.
fn group(nodes: usize) -> Group {
    static NEXT: AtomicU8 = AtomicU8::new(1);
    let (pid, group) = (std::process::id(), NEXT.fetch_add(1, SeqCst));
    let (a, b) = (1 + pid / 250 % 250, 1 + pid % 250);
    let addresses = (0..nodes).map(|n| format!("127.{a}.{b}.{group}:{}", 7100 + n));
    Group {
        temp: tempfile::tempdir().unwrap(),
        addresses: addresses.collect(),
        running: (0..nodes).map(|_| None).collect(),
    }
}

fn started(nodes: usize) -> Group {
    let mut group = group(nodes);
    (0..nodes).for_each(|node| group.start(node));
    group
}

impl Drop for Group {
    fn drop(&mut self) {
        (0..self.running.len()).for_each(|node| self.kill(node));
    }
}

/// What it printed and how it ended.
type Ended = (Option<i32>, String, String);

impl Group {
    fn dir(&self, node: usize) -> PathBuf {
        self.temp.path().join(format!("node{node}"))
    }

    fn list(&self) -> String {
        self.addresses.join(",")
    }

    fn command(&self, node: usize) -> Command {
        let mut command = Command::new(PROGRAM);
        command
            .arg(self.dir(node))
            .arg("node")
            .arg(node.to_string());
        command.arg(self.list());
        command.stdin(Stdio::null()).stdout(Stdio::piped());
        let mut said = fs::File::options();
        let said = said.create(true).append(true).open(self.said_file(node));
        command.stderr(said.unwrap());
        command
    }

    fn said_file(&self, node: usize) -> PathBuf {
        self.temp.path().join(format!("said{node}"))
    }

    fn said(&self, node: usize) -> String {
        fs::read_to_string(self.said_file(node)).unwrap()
    }

    fn start(&mut self, node: usize) {
        self.running[node] = Some(self.command(node).spawn().unwrap());
    }

    /// Like `kill -9`.
    fn kill(&mut self, node: usize) {
        if let Some(mut child) = self.running[node].take() {
            let _ = child.kill();
            let out = child.wait_with_output().unwrap();
            assert_eq!(out.stdout, b"", "nothing on stdout");
        }
    }

    fn signal(&self, node: usize, signal: &str) {
        let pid = self.running[node].as_ref().unwrap().id().to_string();
        let done = Command::new("kill").args([signal, &pid]).status().unwrap();
        assert!(done.success());
    }

    fn connect(&self, node: usize) -> Option<Client> {
        Client::to(&self.addresses[node])
    }

    /// Asks these nodes in turn until one says something else than `retry`.
    fn insist(&self, nodes: &[usize], line: &str) -> String {
        let start = Instant::now();
        for node in nodes.iter().cycle() {
            let answer = self.connect(*node).and_then(|mut client| client.ask(line));
            match answer {
                Some(answer) if answer != "retry" => return answer,
                _ => sleep(Duration::from_millis(20)),
            }
            assert!(
                start.elapsed() < TEN_SECONDS,
                "{line}: only retry for 10 seconds"
            );
        }
        unreachable!("there is a node")
    }

    /// Another command on the folder of a node.
    fn run(&self, node: usize, args: &[&str]) -> Ended {
        run(&self.dir(node), args)
    }

    /// Waits until the node ends by itself.
    fn ended(&mut self, node: usize) -> Option<i32> {
        let start = Instant::now();
        let child = self.running[node].as_mut().unwrap();
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                self.running[node] = None;
                return status.code();
            }
            assert!(start.elapsed() < TEN_SECONDS, "it doesn't end");
            sleep(Duration::from_millis(10));
        }
    }
}

fn run(dir: &Path, args: &[&str]) -> Ended {
    let mut command = Command::new(PROGRAM);
    let output = command.arg(dir).args(args).stdin(Stdio::null()).output();
    let output = output.unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (
        output.status.code(),
        text(output.stdout),
        text(output.stderr),
    )
}

struct Client {
    stream: TcpStream,
    reader: BufReader<TcpStream>,
}

impl Client {
    fn to(address: &str) -> Option<Client> {
        let address = address.parse().unwrap();
        let stream = TcpStream::connect_timeout(&address, Duration::from_secs(5)).ok()?;
        stream.set_read_timeout(Some(TEN_SECONDS)).unwrap();
        stream.set_nodelay(true).unwrap();
        let reader = BufReader::new(stream.try_clone().unwrap());
        Some(Client { stream, reader })
    }

    /// Doesn't care whether it arrives.
    fn send(&mut self, bytes: &[u8]) {
        let _ = self.stream.write_all(bytes);
    }

    /// `None` if the connection ended first.
    fn hear(&mut self) -> Option<String> {
        let mut line = Vec::new();
        self.reader.read_until(b'\n', &mut line).ok()?;
        let whole = line.pop() == Some(b'\n');
        whole.then(|| String::from_utf8_lossy(&line).into())
    }

    fn ask(&mut self, line: &str) -> Option<String> {
        self.send(format!("{line}\n").as_bytes());
        self.hear()
    }

    /// The same, but a `retry` is no answer. On a busy computer it can come at any time.
    fn insist(&mut self, line: &str) -> String {
        let start = Instant::now();
        loop {
            match self.ask(line).expect("the connection stays") {
                answer if answer != "retry" => return answer,
                _ => assert!(start.elapsed() < TEN_SECONDS, "{line}: only retry"),
            }
        }
    }

    /// Sends all lines, and only then reads the answers. All of it again if one of them is `retry`.
    fn insist_together(&mut self, lines: &[String]) -> Vec<String> {
        for _ in 0..5 {
            self.send((lines.join("\n") + "\n").as_bytes());
            let answers: Vec<String> = lines.iter().map(|_| self.hear().unwrap()).collect();
            if !answers.contains(&"retry".into()) {
                return answers;
            }
        }
        panic!("there is always a retry");
    }
}

#[test]
fn the_example() {
    let mut group = started(3);
    assert_eq!(group.insist(&[0], "put milk 2"), "ok 1");
    assert_eq!(group.insist(&[0], "get milk"), "value 2");
    group.kill(0);
    assert_eq!(group.insist(&[1], "get milk"), "value 2");
    assert_eq!(group.insist(&[2], "get milk"), "value 2");
    assert_eq!(group.insist(&[2], "put milk 3"), "ok 2");
    assert_eq!(group.insist(&[1], "del bread"), "ok 3");
    // It comes back and catches up without any help. The others go one after the other.
    group.start(0);
    assert_eq!(group.insist(&[0], "get milk"), "value 3");
    group.kill(1);
    assert_eq!(group.insist(&[0], "get milk"), "value 3");
    group.start(1);
    assert_eq!(group.insist(&[1], "get bread"), "none");
    group.kill(2);
    assert_eq!(group.insist(&[0], "get milk"), "value 3");
    assert_eq!(group.insist(&[1], "get milk"), "value 3");
}

#[test]
fn groups_of_1_to_7() {
    thread::scope(|scope| {
        for nodes in 1..=7 {
            scope.spawn(move || {
                let mut group = started(nodes);
                let all: Vec<usize> = (0..nodes).collect();
                assert_eq!(group.insist(&all, "put a 1"), "ok 1");
                let more_than_half = nodes / 2 + 1;
                (more_than_half..nodes).for_each(|node| group.kill(node));
                for node in 0..more_than_half {
                    assert_eq!(group.insist(&[node], "get a"), "value 1");
                }
                assert_eq!(group.insist(&all[..more_than_half], "put a 2"), "ok 2");
                if nodes > 1 {
                    // One less, and nobody says anything any more.
                    group.kill(0);
                    let mut client = group.connect(1.min(nodes - 1)).into_iter();
                    let answers = client.by_ref().flat_map(|mut client| {
                        ["get a", "put a 3"].map(|line| client.ask(line).unwrap())
                    });
                    assert!(answers.into_iter().all(|answer| answer == "retry"));
                }
            });
        }
    });
}

#[test]
fn each_line_has_one_answer() {
    let group = started(3);
    group.insist(&[0, 1, 2], "put start 0");
    let long_key = "k".repeat(1024);
    let longest = "v".repeat(1_000_000);
    let lines: Vec<(String, &str)> = [
        ("put a 1", "ok"),
        ("get a", "value 1"),
        ("put a b c  d ", "ok"),
        ("get a", "value b c  d "),
        ("put a ", "ok"),
        ("get a", "value "),
        ("put a 1\r", "ok"),
        ("get a", "value 1\r"),
        ("put a x ttl 5s", "ok"),
        ("get a", "value x ttl 5s"),
        ("put a ttl 5", "ok"),
        ("get a", "value ttl 5"),
        ("put a x ttl 0", "error"),
        ("put a x ttl 1000000001", "error"),
        ("put a x ttl 99999999999999999999999", "error"),
        ("get a", "value ttl 5"),
        ("put a x ttl 1000000000", "ok"),
        ("get a", "value x"),
        ("put a x y  ttl 0500", "ok"),
        ("get a", "value x y "),
        ("put a  ttl 500", "ok"),
        ("get a", "value "),
        ("swap a  x ttl 5", "ok"),
        ("get a", "value x ttl 5"),
        ("swap a x ttl 5 y", "no"),
        ("put a 1 ttl 500", "ok"),
        ("swap a 1 2", "ok"),
        ("del a", "ok"),
        ("get a", "none"),
        ("del a", "ok"),
        ("", "error"),
        (" ", "error"),
        ("put a", "error"),
        ("put", "error"),
        ("put  1", "error"),
        ("get", "error"),
        ("get ", "error"),
        ("get a b", "error"),
        ("get a ", "error"),
        ("del ", "error"),
        ("del a b", "error"),
        ("GET a", "error"),
        ("get a\r", "none"),
        ("compact", "error"),
        ("scan", "error"),
        ("minikv node 1", "error"),
        ("swap a 1 2", "no"),
        ("swap a  2", "no"),
        ("put a 1", "ok"),
        ("swap a 2 3", "no"),
        ("swap a 11 3", "no"),
        ("swap a 1 b c  ttl 5", "ok"),
        ("get a", "value b c  ttl 5"),
        ("swap a b c", "no"),
        ("swap a", "error"),
        ("swap a 1", "error"),
        ("swap", "error"),
        ("swap  1 2", "error"),
        ("put a 1", "ok"),
        ("swap a 1 ", "ok"),
        ("get a", "value "),
        ("swap a  ", "ok"),
        ("swap a   x", "ok"),
        ("get a", "value  x"),
        ("swap a  x", "no"),
        ("put a 1", "ok"),
        ("swap a 1 2", "ok"),
        ("swap a 1 3", "no"),
        ("swap a 2 4", "ok"),
        ("del a", "ok"),
        ("swap a 4 5", "no"),
        ("get a", "none"),
        ("get \u{e4}\u{0}", "none"),
    ]
    .map(|(line, answer)| (line.to_string(), answer))
    .into();
    let mut lines = lines;
    lines.push((format!("put {long_key} {longest}"), "ok"));
    lines.push((format!("put {long_key}k 1"), "error"));
    lines.push((format!("get {long_key}k"), "error"));
    lines.push((format!("put {long_key} {longest}v"), "error"));
    lines.push((format!("put b {longest}{longest}{longest}"), "error"));
    lines.push(("get b".into(), "none"));
    // The longest right line.
    let (one, other) = ("1".repeat(1_000_000), "2".repeat(1_000_000));
    lines.push((format!("put {long_key} {one}"), "ok"));
    lines.push((format!("swap {long_key} {other} {one}"), "no"));
    lines.push((format!("swap {long_key} {one} {other}"), "ok"));
    lines.push((format!("swap {long_key} {other}2 {one}"), "error"));
    lines.push((format!("swap {long_key} {other} {one}1"), "error"));
    lines.push((format!("swap {long_key}k 1 2"), "error"));
    lines.push((format!("put {long_key} {one} ttl 1000000000"), "ok"));
    lines.push((format!("put {long_key} {one}1 ttl 5"), "error"));
    lines.push((format!("swap {long_key} {one} {other}"), "ok"));
    lines.push((format!("swap {long_key} {other} {longest}"), "ok"));

    // One after the other on each node, and all together without waiting.
    for node in 0..3 {
        let mut client = group.connect(node).unwrap();
        for (line, expected) in &lines {
            check(line, &client.insist(line), expected);
        }
        let value = client.insist(&format!("get {long_key}"));
        assert!(value == format!("value {longest}"));
        let all: Vec<String> = lines.iter().map(|(line, _)| line.clone()).collect();
        let answers = client.insist_together(&all);
        for ((line, expected), answer) in lines.iter().zip(&answers) {
            check(line, answer, expected);
        }
    }

    fn check(line: &str, answer: &str, expected: &str) {
        let line = &line[..line.len().min(50)];
        match expected {
            "ok" => {
                let number = answer.strip_prefix("ok ").map(|n| n.parse::<u64>());
                assert!(matches!(number, Some(Ok(1..))), "{line}: {answer}");
            }
            "error" => assert!(answer.starts_with("error"), "{line}: {answer:.50}"),
            _ => assert!(answer == expected, "{line}: {answer:.50}"),
        }
    }
}

/// Everybody counts one up with `swap`, while nodes are killed and frozen. Each step has one winner, so the
/// counter shows how often somebody won, whether they heard of it or not.
#[test]
fn only_one_swap_wins_whatever_happens() {
    let mut group = started(3);
    group.insist(&[0, 1, 2], "put n 0");
    let stop = AtomicBool::new(false);
    let addresses = group.addresses.clone();
    let winners: Mutex<BTreeMap<u64, String>> = Mutex::default();
    let unsure = AtomicU64::new(0);
    thread::scope(|scope| {
        for i in 0..10usize {
            let (stop, addresses, winners, unsure) = (&stop, &addresses, &winners, &unsure);
            scope.spawn(move || {
                let mut turn = i;
                while !stop.load(SeqCst) {
                    turn += 1;
                    let Some(mut client) = Client::to(&addresses[turn % 3]) else {
                        continue;
                    };
                    let time = Some(Duration::from_secs(6));
                    client.stream.set_read_timeout(time).unwrap();
                    while let Some(value) = client.ask("get n").filter(|a| a != "retry") {
                        let n: u64 = value.strip_prefix("value ").unwrap().parse().unwrap();
                        let answer = client.ask(&format!("swap n {n} {}", n + 1));
                        match answer.as_deref() {
                            Some("no") => {}
                            None | Some("retry") => {
                                unsure.fetch_add(1, SeqCst);
                                break;
                            }
                            Some(ok) => {
                                assert!(ok.starts_with("ok "), "{ok}");
                                let before = winners.lock().unwrap().insert(n + 1, ok.into());
                                assert_eq!(before, None, "two won {}", n + 1);
                            }
                        }
                        if stop.load(SeqCst) {
                            return;
                        }
                    }
                }
            });
        }
        for round in 0..6 {
            sleep(Duration::from_millis(400));
            let node = round % 3;
            if round == 2 {
                group.signal(node, "-STOP");
                sleep(Duration::from_millis(2500));
                group.signal(node, "-CONT");
            } else {
                group.kill(node);
                sleep(Duration::from_millis(100 * round as u64));
                group.start(node);
            }
            group.insist(&[(node + 1) % 3, (node + 2) % 3], "get n");
        }
        stop.store(true, SeqCst);
    });
    let winners = winners.into_inner().unwrap();
    let last = group.insist(&[0, 1, 2], "get n");
    let last: u64 = last.strip_prefix("value ").unwrap().parse().unwrap();
    let heard = winners.len() as u64;
    assert!(heard > 100, "too little happened: {heard}");
    assert!((heard..=heard + unsure.load(SeqCst)).contains(&last));
    // The numbers of the writes go up like the counter.
    let numbers = winners.values().map(|ok| ok[3..].parse::<u64>().unwrap());
    assert!(numbers.is_sorted_by(|a, b| a < b));
}

/// The user's example with real nodes and a real clock. Each of them is asked, and one after the other is
/// killed and comes back.
#[test]
fn a_key_that_ends_by_itself() {
    let mut group = started(3);
    assert_eq!(group.insist(&[0], "put lock anna ttl 3"), "ok 1");
    let start = Instant::now();
    group.insist(&[1], "put other anna ttl 3");
    group.insist(&[2], "put stays 1 ttl 1000");
    assert!(group.insist(&[1], "swap lock anna bert").starts_with("ok "));
    for node in 0..3 {
        assert_eq!(group.insist(&[node], "get other"), "value anna");
    }
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "this computer is too slow"
    );
    group.kill(0);
    sleep(Duration::from_millis(3500));
    assert_eq!(group.insist(&[1], "swap other anna bert"), "no");
    assert_eq!(group.insist(&[2], "get other"), "none");
    group.start(0);
    assert_eq!(group.insist(&[0], "get other"), "none");
    for node in 0..3 {
        assert_eq!(group.insist(&[node], "get lock"), "value bert");
        assert_eq!(group.insist(&[node], "get stays"), "value 1");
    }
    // On the folder of a stopped node, the clock counts too.
    group.insist(&[0], "put soon 1 ttl 4");
    let start = Instant::now();
    sleep(Duration::from_millis(1500));
    (0..3).for_each(|node| group.kill(node));
    let scan = "lock\tbert\nsoon\t1\nstays\t1\n";
    assert_eq!(group.run(0, &["scan"]).1, scan);
    assert_eq!(group.run(0, &["get", "soon"]).0, Some(0));
    assert!(
        start.elapsed() < Duration::from_secs(4),
        "this computer is too slow"
    );
    sleep(Duration::from_millis(2700));
    assert_eq!(group.run(0, &["get", "soon"]).0, Some(1));
    assert_eq!(group.run(0, &["scan"]).1, "lock\tbert\nstays\t1\n");
}

/// The file was written by the program from before there were keys with an end on nodes.
#[test]
fn a_node_from_before_keeps_working() {
    let temp = tempfile::tempdir().unwrap();
    let before = include_bytes!("stores/before-ends.node");
    fs::write(temp.path().join("minikv.node"), before).unwrap();
    let scan = |expected: &str| {
        let (code, out, said) = run(temp.path(), &["scan"]);
        assert_eq!((code, &out[..], &said[..]), (Some(0), expected, ""));
    };
    scan("milk\t3\nnote\tx ttl 5s\n");
    let address = "127.77.77.77:7099";
    let mut command = Command::new(PROGRAM);
    command.arg(temp.path()).args(["node", "0", address]);
    let mut child = command.spawn().unwrap();
    let start = Instant::now();
    let mut client = loop {
        match Client::to(address) {
            Some(client) => break client,
            None => sleep(Duration::from_millis(20)),
        }
        assert!(start.elapsed() < TEN_SECONDS);
    };
    assert_eq!(client.insist("get milk"), "value 3");
    assert_eq!(client.insist("put milk 4 ttl 1000"), "ok 6");
    assert_eq!(client.insist("swap milk 4 5"), "ok 7");
    sleep(Duration::from_millis(1500));
    child.kill().unwrap();
    child.wait().unwrap();
    scan("milk\t5\nnote\tx ttl 5s\n");
}

#[test]
fn a_line_that_was_cut_off_does_nothing() {
    let group = started(3);
    group.insist(&[0], "put milk 2");
    let mut client = group.connect(0).unwrap();
    // The answers come although the client has closed its direction.
    client.send(b"put bread 1\nput milk 25");
    client.stream.shutdown(Shutdown::Write).unwrap();
    assert!(client.hear().unwrap().starts_with("ok "));
    assert_eq!(client.hear(), None);
    assert_eq!(group.insist(&[0], "get milk"), "value 2");
    assert_eq!(group.insist(&[0], "get bread"), "value 1");
}

#[test]
fn many_lines_without_waiting() {
    let group = started(3);
    group.insist(&[0, 1, 2], "put start 0");
    thread::scope(|scope| {
        for node in 0..3 {
            let group = &group;
            scope.spawn(move || {
                let mut client = group.connect(node).unwrap();
                // Nothing is read before all is sent.
                let mut lines = Vec::new();
                for i in 0..30_000 {
                    lines.push(format!("put {node}.{} {i}", i % 10));
                    if i % 100 == 0 {
                        lines.push(format!("get {node}.{}", i % 10));
                    }
                }
                let mut last = 0;
                let mut answers = client.insist_together(&lines).into_iter();
                for i in 0..30_000 {
                    let answer = answers.next().unwrap();
                    let number: u64 = answer.strip_prefix("ok ").unwrap().parse().unwrap();
                    assert!(number > last);
                    last = number;
                    if i % 100 == 0 {
                        assert_eq!(answers.next().unwrap(), format!("value {i}"));
                    }
                }
            });
        }
    });
}

/// Clients that are quiet, send rubbish, never end their line or never read. All others are served as if
/// they weren't there.
#[test]
fn bad_clients_hold_nobody_up() {
    let mut group = started(3);
    let big = format!("put big {}", "x".repeat(1_000_000));
    group.insist(&[0, 1, 2], &big);
    let mut bad = Vec::new();
    for i in 0..90 {
        let mut client = group.connect(i % 3).unwrap();
        client
            .stream
            .set_write_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        match i / 3 % 6 {
            0 => {}
            1 => client.send(b"put a"),
            2 => client.send(&[0xff; 100_000]),
            // The start of what another node says, and then something else.
            3 => client.send(b"\0minikv node 1\n\xff\xff\xff\xff and so on and so on and so on"),
            4 => client.send(b"\0minikv nod"),
            // Wants 30 MB and reads nothing.
            _ => client.send("get big\n".repeat(30).as_bytes()),
        }
        bad.push(client);
    }
    thread::scope(|scope| {
        for i in 0..60 {
            let group = &group;
            scope.spawn(move || {
                let mut client = group.connect(i % 3).unwrap();
                for n in 0..20 {
                    let start = Instant::now();
                    let answer = client.insist(&format!("put good{i} {n}"));
                    assert!(answer.starts_with("ok "), "{answer}");
                    let answer = client.insist(&format!("get good{i}"));
                    assert_eq!(answer, format!("value {n}"));
                    assert!(start.elapsed() < Duration::from_secs(5));
                }
            });
        }
    });
    // Those that didn't read get their answers when they do.
    for client in &mut bad[15..18] {
        for _ in 0..30 {
            assert_eq!(client.hear().unwrap().len(), 6 + 1_000_000);
        }
    }
    for client in &mut bad[3..6] {
        assert!(client.ask("").unwrap().starts_with("error"));
    }
    for child in group.running.iter_mut().flatten() {
        assert!(child.try_wait().unwrap().is_none(), "it still runs");
    }
}

/// More clients than a node keeps: the new ones are served, and the ones that say something too.
/// Answers that nobody reads must not fill the memory.
#[test]
fn clients_that_read_nothing_cost_little() {
    let group = started(1);
    group.insist(&[0], &format!("put big {}", "x".repeat(1_000_000)));
    let mut silent: Vec<Client> = (0..80).map(|_| group.connect(0).unwrap()).collect();
    for client in &mut silent {
        client.send("get big\n".repeat(40).as_bytes());
    }
    sleep(Duration::from_secs(2));
    let status = format!("/proc/{}/status", group.running[0].as_ref().unwrap().id());
    let status = fs::read_to_string(status).unwrap();
    let used = status.lines().find_map(|line| line.strip_prefix("VmRSS:"));
    let used: usize = used
        .unwrap()
        .trim()
        .trim_end_matches(" kB")
        .parse()
        .unwrap();
    assert!(used < 400_000, "{used} kB");
    // The others don't notice, and whoever reads at last gets everything.
    assert_eq!(group.insist(&[0], "get a"), "none");
    for _ in 0..40 {
        assert_eq!(silent[7].hear().unwrap().len(), 1_000_006);
    }
}

/// After one `swap`, the node looks at all writes for the next one. That must not cost memory for ever.
#[test]
fn many_new_keys_after_a_swap_cost_little() {
    let group = started(1);
    assert_eq!(group.insist(&[0], "swap a b c"), "no");
    let memory = || -> usize {
        let pid = group.running[0].as_ref().unwrap().id();
        let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
        let used = status.lines().find_map(|line| line.strip_prefix("VmRSS:"));
        used.unwrap()
            .trim()
            .trim_end_matches(" kB")
            .parse()
            .unwrap()
    };
    let mut client = group.connect(0).unwrap();
    let before = memory();
    for round in 0..4 {
        let lines = (0..100_000).flat_map(|i| {
            let key = format!("job-{round}-{i}-{}", "x".repeat(100));
            [format!("put {key} 1"), format!("del {key}")]
        });
        client.insist_together(&lines.collect::<Vec<_>>());
    }
    let more = memory().saturating_sub(before);
    assert!(more < 20_000, "{more} kB more");
}

#[test]
fn very_many_clients() {
    let group = started(1);
    group.insist(&[0], "put a 1");
    let mut busy = group.connect(0).unwrap();
    let mut quiet = Vec::new();
    for i in 0..400 {
        quiet.push(group.connect(0).unwrap());
        if i % 20 == 0 {
            assert_eq!(busy.insist("get a"), "value 1");
        }
    }
    assert_eq!(quiet.last_mut().unwrap().insist("get a"), "value 1");
    assert_eq!(group.insist(&[0], "get a"), "value 1");
}

/// Several writers and readers, while nodes are killed, frozen and started all the time. Each writer has
/// a key of its own with growing numbers, so everybody can see whether something goes back.
#[test]
fn nothing_goes_back_whatever_happens() {
    let mut group = started(3);
    group.insist(&[0, 1, 2], "put start 0");
    let stop = AtomicBool::new(false);
    let addresses = group.addresses.clone();
    let oks: Vec<AtomicU64> = (0..4).map(|_| AtomicU64::new(0)).collect();
    // The newest value that somebody was shown, for each key.
    let shown: Mutex<BTreeMap<usize, u64>> = Mutex::default();
    thread::scope(|scope| {
        for writer in 0..4 {
            let (stop, addresses, oks) = (&stop, &addresses, &oks);
            scope.spawn(move || {
                let mut number = 0u64;
                let mut last_ok = 0;
                while !stop.load(SeqCst) {
                    for address in addresses {
                        let Some(mut client) = Client::to(address) else {
                            continue;
                        };
                        client
                            .stream
                            .set_read_timeout(Some(Duration::from_secs(2)))
                            .unwrap();
                        loop {
                            number += 1;
                            let answer = client.ask(&format!("put w{writer} {number}"));
                            let Some(answer) = answer.filter(|answer| answer != "retry") else {
                                break;
                            };
                            let ok: u64 = answer.strip_prefix("ok ").unwrap().parse().unwrap();
                            assert!(ok > last_ok, "ok {ok} after ok {last_ok}");
                            last_ok = ok;
                            oks[writer].store(number, SeqCst);
                            if stop.load(SeqCst) {
                                break;
                            }
                        }
                    }
                }
            });
        }
        for reader in 0..4usize {
            let (stop, addresses, oks, shown) = (&stop, &addresses, &oks, &shown);
            scope.spawn(move || {
                let mut turn = reader;
                while !stop.load(SeqCst) {
                    turn += 1;
                    let Some(mut client) = Client::to(&addresses[turn % addresses.len()]) else {
                        continue;
                    };
                    client
                        .stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    for key in (0..4).cycle().take(40) {
                        let ok = oks[key].load(SeqCst);
                        let least = shown
                            .lock()
                            .unwrap()
                            .get(&key)
                            .copied()
                            .unwrap_or(0)
                            .max(ok);
                        let answer = client.ask(&format!("get w{key}"));
                        let Some(answer) = answer.filter(|answer| answer != "retry") else {
                            break;
                        };
                        let value = match answer.strip_prefix("value ") {
                            Some(value) => value.parse().unwrap(),
                            None => 0,
                        };
                        assert!(value >= least, "w{key} is {value} after {least}");
                        let mut shown = shown.lock().unwrap();
                        let newest = shown.entry(key).or_default();
                        *newest = value.max(*newest);
                    }
                }
            });
        }
        for round in 0..8 {
            let node = round * 2 % 3;
            sleep(Duration::from_millis(400));
            if round % 3 == 2 {
                group.signal(node, "-STOP");
                sleep(Duration::from_millis(2500));
                group.signal(node, "-CONT");
            } else {
                group.kill(node);
                sleep(Duration::from_millis(300 * (round as u64 % 4)));
                group.start(node);
            }
            let key = round % 4;
            let all = [(node + 1) % 3, (node + 2) % 3];
            assert!(group
                .insist(&all, &format!("get w{key}"))
                .starts_with("value "));
        }
        stop.store(true, SeqCst);
    });
    let least = |key: usize| {
        let shown = shown.lock().unwrap().get(&key).copied();
        oks[key].load(SeqCst).max(shown.unwrap_or(0))
    };
    let mut answers = Vec::new();
    for key in 0..4 {
        assert!(least(key) > 50, "too little happened");
        for node in 0..3 {
            let answer = group.insist(&[node], &format!("get w{key}"));
            let value: u64 = answer.strip_prefix("value ").unwrap().parse().unwrap();
            assert!(value >= least(key));
            answers.push((key, value));
        }
    }
    // On the disks it is the same, once the nodes are stopped.
    sleep(Duration::from_millis(2500));
    for node in 0..3 {
        group.kill(node);
        let (code, scan, said) = group.run(node, &["scan"]);
        assert_eq!((code, &said[..]), (Some(0), ""));
        for (key, value) in &answers {
            assert!(scan.contains(&format!("w{key}\t{value}\n")), "node {node}");
        }
    }
}

#[test]
fn a_frozen_leader_gives_no_old_answers() {
    for node in 0..3 {
        let group = started(3);
        group.insist(&[node], "put milk 2");
        let mut early = group.connect(node).unwrap();
        assert_eq!(early.insist("get milk"), "value 2");
        group.signal(node, "-STOP");
        early.send(b"get milk\nput milk never\n");
        let others = [(node + 1) % 3, (node + 2) % 3];
        assert_eq!(group.insist(&others, "put milk 3"), "ok 2");
        group.signal(node, "-CONT");
        let answer = early.hear().unwrap();
        assert!(["value 3", "retry"].contains(&&answer[..]), "{answer}");
        // This client still waits, so its write may be done, but then it is a new one.
        let expected = match &early.hear().unwrap()[..] {
            "ok 3" => "value never",
            answer => {
                assert_eq!(answer, "retry");
                "value 3"
            }
        };
        assert_eq!(group.insist(&[node], "get milk"), expected);
    }
}

#[test]
fn a_node_that_was_away_long_catches_up() {
    let mut group = started(3);
    group.insist(&[0], "put a 1");
    group.kill(2);
    let mut client = group.connect(0).unwrap();
    let value = "x".repeat(1000);
    let lines = (0..20_000).map(|i| format!("put key{} {i} {value}", i % 7000));
    let mut lines: Vec<String> = lines.collect();
    lines.push("put last 1".into());
    let answers = client.insist_together(&lines);
    assert!(answers.iter().all(|answer| answer.starts_with("ok ")));
    group.start(2);
    assert_eq!(group.insist(&[2], "get last"), "value 1");
    group.kill(0);
    let expected = format!("value 19999 {value}");
    assert!(group.insist(&[2, 1], &format!("get key{}", 19_999 % 7000)) == expected);
    group.kill(1);
    group.start(0);
    assert!(group.insist(&[2, 0], &format!("get key{}", 19_999 % 7000)) == expected);
}

#[test]
fn a_lost_folder() {
    let mut group = started(3);
    group.insist(&[0], "put milk 2");
    group.kill(1);
    fs::remove_dir_all(group.dir(1)).unwrap();
    group.kill(2);
    // Not all others are there, so it waits, and so does everybody.
    group.start(1);
    sleep(Duration::from_secs(5));
    for node in [0, 1] {
        for line in ["get milk", "put milk 3"] {
            assert_eq!(group.connect(node).unwrap().ask(line).unwrap(), "retry");
        }
    }
    assert!(group.said(1).contains("empty now"), "{}", group.said(1));
    group.start(2);
    assert_eq!(group.insist(&[1], "get milk"), "value 2");
    sleep(Duration::from_secs(2));
    group.kill(0);
    assert_eq!(group.insist(&[1, 2], "get milk"), "value 2");
}

#[test]
fn the_folder_belongs_to_the_node() {
    let mut group = started(3);
    group.insist(&[0], "put milk 2");
    group.insist(&[0], "put bread 1");
    let refused = |group: &Group, args: &[&str]| {
        let (code, out, said) = group.run(0, args);
        assert_eq!((code, &out[..]), (Some(3), ""), "{args:?}");
        assert!(
            said.starts_with("minikv: ") && said.ends_with('\n'),
            "{said}"
        );
    };
    let copy = group.dir(0).with_file_name("copy");
    let copy = copy.to_str().unwrap();
    let writers: [&[&str]; 10] = [
        &["swap", "milk", "2", "3"],
        &["swap", "milk", "1", "3"],
        &["put", "a", "1"],
        &["put", "a", "1", "ttl", "5"],
        &["del", "milk"],
        &["repair"],
        &["load"],
        &["batch"],
        &["compact"],
        // The same node once more, and another one.
        &["node", "0", &group.list()],
    ];
    writers[..7].iter().for_each(|args| refused(&group, args));
    refused(&group, &["get", "milk"]);
    refused(&group, &["scan"]);
    refused(&group, &["count"]);
    refused(&group, &["backup", copy]);
    sleep(Duration::from_millis(1500));
    (0..3).for_each(|node| group.kill(node));
    let before = fs::read(group.dir(0).join("minikv.node")).unwrap();
    writers[..7].iter().for_each(|args| refused(&group, args));
    let quiet = |out: &str| (Some(0), out.to_string(), String::new());
    assert_eq!(group.run(0, &["get", "milk"]), quiet("2\n"));
    assert_eq!(group.run(0, &["scan"]), quiet("bread\t1\nmilk\t2\n"));
    assert_eq!(group.run(0, &["get", "x"]).0, Some(1));
    assert_eq!(group.run(0, &["scan", "limit", "1"]), quiet("bread\t1\n"));
    let after = ["scan", "after", "bread", "limit", "5"];
    assert_eq!(group.run(0, &after), quiet("milk\t2\n"));
    assert_eq!(group.run(0, &["count"]), quiet("2\n"));
    assert_eq!(group.run(0, &["count", "mi"]), quiet("1\n"));
    // The copy is an ordinary store.
    assert_eq!(group.run(0, &["backup", copy]), quiet("ok 2\n"));
    let of_copy = |args: &[&str]| {
        let output = Command::new(PROGRAM).arg(copy).args(args).output().unwrap();
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(of_copy(&["scan"]), "bread\t1\nmilk\t2\n");
    assert_eq!(of_copy(&["put", "eggs", "6"]), "ok 3\n");

    // Another place or another list than before.
    let list = group.list();
    let mut other = group.addresses.clone();
    other.swap(1, 2);
    let mut longer = group.addresses.clone();
    longer.push("127.0.0.1:7199".into());
    refused(&group, &["node", "1", &list]);
    refused(&group, &["node", "0", &other.join(",")]);
    refused(&group, &["node", "0", &longer.join(",")]);
    refused(&group, &["node", "0", &group.addresses[..1].join(",")]);
    let after = fs::read(group.dir(0).join("minikv.node")).unwrap();
    assert!(before == after, "nothing was changed");
    (0..3).for_each(|node| group.start(node));
    assert_eq!(group.insist(&[0], "get milk"), "value 2");
    refused(&group, &["node", "0", &list]);
    assert_eq!(group.insist(&[0], "get milk"), "value 2");
}

#[test]
fn an_ordinary_store_is_no_node() {
    let group = group(1);
    assert_eq!(group.run(0, &["put", "milk", "2"]).0, Some(0));
    let (code, _, said) = group.run(0, &["node", "0", &group.list()]);
    assert_eq!(code, Some(3), "{said}");
    assert_eq!(group.run(0, &["get", "milk"]).1, "2\n");
    // Also when its data is lost.
    fs::remove_file(group.dir(0).join("minikv.data")).unwrap();
    assert_eq!(group.run(0, &["node", "0", &group.list()]).0, Some(3));
}

#[test]
fn wrong_commands() {
    let group = group(1);
    let eight = (0..8)
        .map(|n| format!("h:{}", 1 + n))
        .collect::<Vec<_>>()
        .join(",");
    for args in [
        &["node"][..],
        &["node", "0"],
        &["node", "0", ""],
        &["node", "0", "h"],
        &["node", "0", "h:"],
        &["node", "0", ":1"],
        &["node", "0", "h:0"],
        &["node", "0", "h:65536"],
        &["node", "0", "h:+1"],
        &["node", "0", "h:1,"],
        &["node", "0", "h:1, i:1"],
        &["node", "0", "h:1,h:1"],
        &["node", "1", "h:1"],
        &["node", "-1", "h:1"],
        &["node", "+0", "h:1"],
        &["node", "", "h:1"],
        &["node", "x", "h:1"],
        &["node", "0", "h:1", "i:1"],
        &["node", "0", &eight],
    ] {
        let (code, out, said) = group.run(0, args);
        assert_eq!((code, &out[..]), (Some(2), ""), "{args:?}: {said}");
        assert!(!group.dir(0).exists());
    }
    // An address that isn't ours, and one that somebody else has.
    let (code, _, said) = group.run(0, &["node", "0", "192.0.2.1:7000"]);
    assert_eq!(code, Some(3), "{said}");
    let taken = std::net::TcpListener::bind(&group.addresses[0]).unwrap();
    let (code, _, said) = run(&group.dir(9), &["node", "0", &group.list()]);
    assert_eq!(code, Some(3), "{said}");
    drop(taken);
}

#[test]
fn damage_and_a_full_disk_end_a_node() {
    let mut group = started(3);
    group.insist(&[0], "put milk 2");
    sleep(Duration::from_millis(1500));
    group.kill(0);
    let path = group.dir(0).join("minikv.node");
    let good = fs::read(&path).unwrap();
    // Anywhere in what it holds.
    for at in [
        0,
        100,
        4096,
        8200,
        12288,
        good.len() / 2 + 6200,
        good.len() - 1,
    ] {
        let mut bad = good.clone();
        bad[at] ^= 4;
        fs::write(&path, &bad).unwrap();
        group.start(0);
        assert_eq!(group.ended(0), Some(3), "wrong byte {at}");
        assert_eq!(group.run(0, &["get", "milk"]).0, Some(3));
        assert_eq!(group.run(0, &["scan"]).0, Some(3));
        assert!(fs::read(&path).unwrap() == bad, "it was changed");
    }
    assert!(group.said(0).contains("damaged"));
    fs::remove_file(&path).unwrap();
    group.start(0);
    assert_eq!(group.ended(0), Some(3), "a lost file");
    fs::write(&path, &good).unwrap();

    // Files can't get bigger than 40 KB for this one.
    let mut command = Command::new("bash");
    let small = "trap '' XFSZ; ulimit -f 40; exec \"$@\"";
    command
        .args(["-c", small, "bash", PROGRAM])
        .arg(group.dir(0));
    command
        .args(["node", "0", &group.list()])
        .stderr(Stdio::null());
    group.running[0] = Some(command.spawn().unwrap());
    assert_eq!(group.insist(&[0], "get milk"), "value 2");
    let mut last = String::new();
    for i in 0..30 {
        last = "y".repeat(1000 + i);
        assert!(group
            .insist(&[1, 2], &format!("put a {last}"))
            .starts_with("ok "));
    }
    assert_eq!(group.ended(0), Some(3));
    // The others go on, and with more room it does too.
    assert!(group.insist(&[1, 2], "get a") == format!("value {last}"));
    group.start(0);
    assert!(group.insist(&[0], "get a") == format!("value {last}"));
}

#[test]
fn nodes_with_different_lists_say_so() {
    let mut group = group(3);
    group.start(0);
    group.start(1);
    let mut other = group.addresses.clone();
    other.swap(0, 1);
    let mut command = Command::new(PROGRAM);
    command
        .arg(group.dir(2))
        .args(["node", "2", &other.join(",")]);
    let stderr = fs::File::create(group.said_file(2)).unwrap();
    group.running[2] = Some(command.stderr(stderr).spawn().unwrap());
    assert_eq!(group.insist(&[0, 1], "put a 1"), "ok 1");
    let start = Instant::now();
    while !group.said(2).contains("another list") || !group.said(0).contains("another list") {
        assert!(start.elapsed() < TEN_SECONDS);
        sleep(Duration::from_millis(100));
    }
    assert_eq!(group.connect(2).unwrap().ask("get a").unwrap(), "retry");
    let lines = group.said(0).lines().count();
    assert!(lines < 5, "not again and again: {}", group.said(0));
}

/// With nothing between `ok` and the kill, several times.
#[test]
fn what_was_answered_is_on_other_nodes_too() {
    let mut group = started(3);
    group.insist(&[0], "put n 0");
    for i in 1..=6 {
        let node = i % 3;
        let mut client = group.connect(node).unwrap();
        let answer = client.ask(&format!("put n {i}"));
        let done = answer.is_some_and(|answer| answer.starts_with("ok "));
        group.kill(node);
        let others = [(node + 1) % 3, (node + 2) % 3];
        let value = group.insist(&others, "get n");
        if done {
            assert_eq!(value, format!("value {i}"));
        }
        group.start(node);
        group.insist(&[node], &format!("put n {i}"));
    }
}

#[test]
fn a_name_for_this_computer_works() {
    let port = 20_000 + std::process::id() % 10_000;
    let dir = tempfile::tempdir().unwrap();
    let mut command = Command::new(PROGRAM);
    let address = format!("localhost:{port}");
    command
        .arg(dir.path().join("n"))
        .args(["node", "0", &address]);
    let mut child = command.spawn().unwrap();
    let start = Instant::now();
    let answer = loop {
        let client = Client::to(&format!("127.0.0.1:{port}"));
        match client.and_then(|mut client| client.ask("put a 1")) {
            Some(answer) if answer != "retry" => break answer,
            _ => sleep(Duration::from_millis(20)),
        }
        assert!(start.elapsed() < TEN_SECONDS);
    };
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(answer, "ok 1");
}

#[test]
fn the_rest_of_the_input_is_no_answer() {
    // A client that closes in the middle of everything leaves nothing behind that hurts.
    let group = started(1);
    group.insist(&[0], "put a 1");
    for i in 0..200 {
        let mut client = group.connect(0).unwrap();
        client.send(format!("put a {i}\nget a\nget a\nput b").as_bytes());
        if i % 2 == 0 {
            let mut some = [0; 3];
            let _ = client.stream.read(&mut some);
        }
    }
    assert!(group.insist(&[0], "get a").starts_with("value "));
    assert_eq!(group.insist(&[0], "get b"), "none");
}
