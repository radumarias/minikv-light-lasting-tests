//! The real program, the way the user calls it.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use minikv::format::{State, PAGE, STATE_LEN};

const PROGRAM: &str = env!("CARGO_BIN_EXE_minikv");

struct Shop {
    _temp: tempfile::TempDir,
    dir: PathBuf,
}

fn shop() -> Shop {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("shop");
    Shop { _temp: temp, dir }
}

impl Shop {
    fn command(&self, args: &[&[u8]]) -> Command {
        let mut command = Command::new(PROGRAM);
        command
            .arg(&self.dir)
            .args(args.iter().map(|a| OsStr::from_bytes(a)));
        command
    }

    fn run(&self, args: &[&[u8]]) -> (i32, Vec<u8>) {
        answer(self.command(args).stdin(Stdio::null()).output().unwrap())
    }

    /// For arguments without a space in them.
    fn say(&self, line: &str) -> (i32, String) {
        let args: Vec<&[u8]> = line.split(' ').map(str::as_bytes).collect();
        let (code, out) = self.run(&args);
        (code, String::from_utf8(out).unwrap())
    }

    fn load(&self, input: &[u8]) -> (i32, Vec<u8>) {
        self.feed(b"load", input)
    }

    fn batch(&self, input: &[u8]) -> (i32, String) {
        let (code, out) = self.feed(b"batch", input);
        (code, String::from_utf8(out).unwrap())
    }

    fn feed(&self, command: &[u8], input: &[u8]) -> (i32, Vec<u8>) {
        let mut child = self
            .command(&[command])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let input = input.to_vec();
        // It may stop reading before the end.
        let feeder = thread::spawn(move || drop(stdin.write_all(&input)));
        let output = child.wait_with_output().unwrap();
        feeder.join().unwrap();
        answer(output)
    }

    fn data(&self) -> PathBuf {
        self.dir.join("minikv.data")
    }
}

fn answer(output: Output) -> (i32, Vec<u8>) {
    let code = output.status.code().expect("it ended by itself");
    let quiet = output.stderr.is_empty();
    assert_eq!(quiet, code < 2, "messages exactly when there is trouble");
    (code, output.stdout)
}

fn oks(range: std::ops::RangeInclusive<u64>) -> String {
    range.map(|n| format!("ok {n}\n")).collect()
}

fn ok(text: &str) -> (i32, String) {
    (0, text.into())
}

#[test]
fn the_example() {
    let shop = shop();
    assert_eq!(shop.say("put milk 2"), ok("ok 1\n"));
    assert_eq!(shop.say("get milk"), ok("2\n"));
    assert_eq!(shop.say("put milk 3"), ok("ok 2\n"));
    assert_eq!(shop.say("put bread 1"), ok("ok 3\n"));
    assert_eq!(shop.say("scan"), ok("bread\t1\nmilk\t3\n"));
    assert_eq!(shop.say("del milk"), ok("ok 4\n"));
    assert_eq!(shop.say("del milk"), ok("ok 5\n"));
    assert_eq!(shop.say("get milk"), (1, "".into()));
    assert_eq!(shop.say("compact"), ok("ok 5\n"));
    assert_eq!(shop.say("scan"), ok("bread\t1\n"));
    assert_eq!(shop.say("put eggs 6"), ok("ok 6\n"));
}

#[test]
fn a_count() {
    let shop = shop();
    shop.load(b"put milk 1\nput milkshake 2\nput eggs 3\nput milk again\nput Milk 4\ndel Milk\n");
    let before = fs::read(shop.data()).unwrap();
    for (say, number) in [
        ("count", 3),
        ("count milk", 2),
        ("count milks", 1),
        ("count milkshake", 1),
        ("count milkshakes", 0),
        ("count mill", 0),
        ("count Milk", 0),
        ("count e", 1),
        ("count z", 0),
        // An empty one.
        ("count ", 3),
    ] {
        assert_eq!(shop.say(say), ok(&format!("{number}\n")), "{say}");
    }
    assert_eq!(shop.run(&[b"count", &[b'm'; 1025]]), (0, b"0\n".to_vec()));
    assert!(fs::read(shop.data()).unwrap() == before);

    // Any bytes, and no key that has ended.
    shop.run(&[b"put", b"\xff\xff \n", b"1"]);
    shop.run(&[b"put", b"\xff", b"1", b"ttl", b"1"]);
    assert_eq!(shop.run(&[b"count", b"\xff\xff"]), (0, b"1\n".to_vec()));
    wait_for_change(&"2\n".to_string(), || {
        String::from_utf8(shop.run(&[b"count", b"\xff"]).1).unwrap()
    });
    assert_eq!(shop.run(&[b"count", b"\xff"]), (0, b"1\n".to_vec()));
    assert_eq!(shop.say("count"), ok("4\n"));
}

/// The user's example, and what a script does with it.
#[test]
fn a_list_in_parts() {
    let shop = shop();
    shop.load(b"put d 4\nput b 2\nput a 1\nput c 3\n");
    let all = "a\t1\nb\t2\nc\t3\nd\t4\n";
    for (say, list) in [
        ("scan", all),
        ("scan limit 2", "a\t1\nb\t2\n"),
        ("scan after b limit 2", "c\t3\nd\t4\n"),
        ("scan after d limit 2", ""),
        ("scan after b", "c\t3\nd\t4\n"),
        ("scan after b limit 1", "c\t3\n"),
        ("scan after bb limit 1", "c\t3\n"),
        ("scan after A limit 1", "a\t1\n"),
        ("scan after  limit 1", "a\t1\n"),
        ("scan after x", ""),
        ("scan limit 4", all),
        ("scan limit 0004", all),
        ("scan limit 5", all),
        ("scan limit 18446744073709551615", all),
        ("scan limit 18446744073709551616", all),
        ("scan limit 99999999999999999999999999", all),
    ] {
        assert_eq!(shop.say(say), ok(list), "{say}");
    }
    let long = vec![b'b'; 2000];
    let list = shop.run(&[b"scan", b"after", &long]);
    assert_eq!(list, (0, b"c\t3\nd\t4\n".to_vec()));

    // Keys that look like a part of the command, and any bytes.
    shop.load(b"put after 5\nput limit 6\nput \xff\xfe 7\nput \xff\xff 8\n");
    assert_eq!(shop.say("scan after after limit 1"), ok("b\t2\n"));
    assert_eq!(
        shop.run(&[b"scan", b"after", b"limit", b"limit", b"1"]),
        (0, b"\xff\xfe\t7\n".to_vec())
    );
    assert_eq!(
        shop.run(&[b"scan", b"after", b"\xff\xfe"]),
        (0, b"\xff\xff\t8\n".to_vec())
    );

    // A key that has ended takes no place, but the list goes on behind it.
    shop.say("put b soon ttl 1");
    wait_for_change(&0, || shop.say("get b").0);
    assert_eq!(shop.say("scan limit 3"), ok("a\t1\nafter\t5\nc\t3\n"));
    assert_eq!(shop.say("scan after b limit 1"), ok("c\t3\n"));
}

#[test]
fn a_swap() {
    let shop = shop();
    let no = || (1, "no\n".to_string());
    // No folder is made, and nothing in an empty one.
    assert_eq!(shop.say("swap seat free anna"), no());
    assert!(!shop.dir.exists());
    fs::create_dir(&shop.dir).unwrap();
    assert_eq!(shop.say("swap seat free anna"), no());
    assert_eq!(
        shop.run(&[b"swap", b"seat", b"", b"anna"]),
        (1, b"no\n".to_vec())
    );
    assert_eq!(fs::read_dir(&shop.dir).unwrap().count(), 0);

    assert_eq!(shop.say("put seat free"), ok("ok 1\n"));
    assert_eq!(shop.say("swap seat free anna"), ok("ok 2\n"));
    let before = fs::read(shop.data()).unwrap();
    for wrong in [
        "swap seat free bob",
        "swap seat ann bob",
        "swap seat annaa bob",
        "swap x free a",
    ] {
        assert_eq!(shop.say(wrong), no());
    }
    assert!(
        fs::read(shop.data()).unwrap() == before,
        "a no changes nothing"
    );
    assert_eq!(shop.say("get seat"), ok("anna\n"));
    // The same value once more is a write too, and so is the way back.
    assert_eq!(shop.say("swap seat anna anna"), ok("ok 3\n"));
    assert_eq!(shop.say("swap seat anna free"), ok("ok 4\n"));
    assert_eq!(shop.say("del seat"), ok("ok 5\n"));
    assert_eq!(shop.say("swap seat free anna"), no());

    // Any bytes, and nothing at all.
    let odd = b" a\n\xff ttl 5";
    assert_eq!(shop.run(&[b"put", b"a key", b""]).0, 0);
    assert_eq!(
        shop.run(&[b"swap", b"a key", b"", odd]),
        (0, b"ok 7\n".to_vec())
    );
    assert_eq!(
        shop.run(&[b"swap", b"a key", odd, b""]),
        (0, b"ok 8\n".to_vec())
    );
    assert_eq!(shop.run(&[b"get", b"a key"]), (0, b"\n".to_vec()));
    // Lines for `load` and `batch` have no swap.
    assert_eq!(
        shop.load(b"put a 1\nswap a 1 2\nput a 3\n"),
        (2, b"ok 9\n".to_vec())
    );
    assert_eq!(shop.batch(b"swap a 1 2\n"), (2, "".into()));
    assert_eq!(shop.say("get a"), ok("1\n"));
}

#[test]
fn a_swap_and_the_time() {
    let shop = shop();
    assert_eq!(shop.say("put a 1 ttl 1"), ok("ok 1\n"));
    assert_eq!(shop.say("put b 1 ttl 1"), ok("ok 2\n"));
    // The new value stays for good.
    assert_eq!(shop.say("swap a 1 2"), ok("ok 3\n"));
    thread::sleep(Duration::from_millis(1100));
    assert_eq!(shop.say("swap b 1 2"), (1, "no\n".into()));
    assert_eq!(shop.say("scan"), ok("a\t2\n"));
}

/// Each of them wants the same seat, again and again. One gets it each time.
#[test]
fn only_one_swap_wins() {
    let shop = shop();
    for round in 0..15 {
        assert_eq!(shop.say("put seat free").0, 0);
        let winners: Vec<usize> = thread::scope(|scope| {
            let all: Vec<_> = (0..10)
                .map(|i| {
                    (
                        i,
                        scope.spawn({
                            let shop = &shop;
                            move || shop.say(&format!("swap seat free name{i}"))
                        }),
                    )
                })
                .collect();
            let done = all
                .into_iter()
                .map(|(i, thread)| (i, thread.join().unwrap()));
            done.filter(|(_, (code, out))| {
                assert!(*code == 0 && out.starts_with("ok ") || *code == 1 && out == "no\n");
                *code == 0
            })
            .map(|(i, _)| i)
            .collect()
        });
        assert_eq!(winners.len(), 1, "round {round}");
        assert_eq!(shop.say("get seat"), ok(&format!("name{}\n", winners[0])));
    }
}

#[test]
fn reading_makes_no_folder() {
    let shop = shop();
    assert_eq!(shop.say("get milk"), (1, "".into()));
    assert_eq!(shop.say("scan"), ok(""));
    assert_eq!(shop.say("scan after a limit 1"), ok(""));
    assert_eq!(shop.say("count"), ok("0\n"));
    assert!(!shop.dir.exists());
    fs::create_dir(&shop.dir).unwrap();
    assert_eq!(shop.say("get milk"), (1, "".into()));
    assert_eq!(shop.say("scan"), ok(""));
    assert_eq!(shop.say("count milk"), ok("0\n"));
    assert_eq!(fs::read_dir(&shop.dir).unwrap().count(), 0);
}

#[test]
fn every_writer_makes_the_folder() {
    for (say, answer) in [
        ("del a", "ok 1\n"),
        ("compact", "ok 0\n"),
        ("load", ""),
        ("batch", "ok 0\n"),
    ] {
        let shop = shop();
        assert_eq!(shop.say(say), ok(answer));
        assert!(shop.data().exists());
    }
}

#[test]
fn other_files_in_the_folder_stay() {
    let shop = shop();
    fs::create_dir(&shop.dir).unwrap();
    let mine = ["data", "minikv", "log", "minikv.txt", "a.tmp"];
    for name in mine {
        fs::write(shop.dir.join(name), name).unwrap();
    }
    assert_eq!(shop.say("get a"), (1, "".into()));
    assert_eq!(shop.say("put a 1"), ok("ok 1\n"));
    assert_eq!(shop.say("compact"), ok("ok 1\n"));
    for name in mine {
        assert_eq!(fs::read_to_string(shop.dir.join(name)).unwrap(), name);
    }
}

#[test]
fn wrong_commands_do_nothing() {
    let shop = shop();
    let long_key = vec![b'k'; 1025];
    let wrong: &[&[&[u8]]] = &[
        &[],
        &[b"put"],
        &[b"put", b"a"],
        &[b"put", b"a", b"b", b"c"],
        &[b"put", b"a", b"b", b"ttl"],
        &[b"put", b"a", b"b", b"ttl", b""],
        &[b"put", b"a", b"b", b"ttl", b"0"],
        &[b"put", b"a", b"b", b"ttl", b"1000000001"],
        &[b"put", b"a", b"b", b"ttl", b"18446744073709551617"],
        &[b"put", b"a", b"b", b"ttl", b"+5"],
        &[b"put", b"a", b"b", b"ttl", b"-5"],
        &[b"put", b"a", b"b", b"ttl", b"1.5"],
        &[b"put", b"a", b"b", b"ttl", b" 5"],
        &[b"put", b"a", b"b", b"ttl", b"5s"],
        &[b"put", b"a", b"b", b"ttl", "\u{665}".as_bytes()],
        &[b"put", b"a", b"b", b"TTL", b"5"],
        &[b"put", b"a", b"b", b"ttl", b"5", b"6"],
        &[b"put", b"a", b"ttl", b"5"],
        &[b"put", b"", b"b", b"ttl", b"5"],
        &[b"del", b"a", b"ttl", b"5"],
        &[b"put", b"", b"b"],
        &[b"put", &long_key, b"b"],
        &[b"del"],
        &[b"del", b""],
        &[b"del", &long_key],
        &[b"del", b"a", b"b"],
        &[b"get"],
        &[b"get", b""],
        &[b"get", &long_key],
        &[b"get", b"a", b"b"],
        &[b"scan", b"a"],
        &[b"scan", b"limit"],
        &[b"scan", b"limit", b""],
        &[b"scan", b"limit", b"0"],
        &[b"scan", b"limit", b"00"],
        &[b"scan", b"limit", b"-1"],
        &[b"scan", b"limit", b"+1"],
        &[b"scan", b"limit", b"1.0"],
        &[b"scan", b"limit", b" 1"],
        &[b"scan", b"limit", b"all"],
        &[b"scan", b"limit", "\u{665}".as_bytes()],
        &[b"scan", b"after"],
        &[b"scan", b"after", b"a", b"limit"],
        &[b"scan", b"after", b"a", b"limit", b"0"],
        &[b"scan", b"after", b"a", b"b"],
        &[b"scan", b"after", b"a", b"b", b"1"],
        &[b"scan", b"limit", b"1", b"after", b"a"],
        &[b"scan", b"after", b"a", b"limit", b"1", b"2"],
        &[b"count", b"a", b"b"],
        &[b"swap"],
        &[b"swap", b"a"],
        &[b"swap", b"a", b"b"],
        &[b"swap", b"a", b"b", b"c", b"d"],
        &[b"swap", b"a", b"b", b"c", b"ttl", b"5"],
        &[b"swap", b"", b"b", b"c"],
        &[b"swap", &long_key, b"b", b"c"],
        &[b"compact", b"a"],
        &[b"load", b"a"],
        &[b"batch", b"a"],
        &[b"PUT", b"a", b"b"],
        &[b""],
    ];
    for args in wrong {
        assert_eq!(shop.run(args), (2, vec![]), "{args:?}");
    }
    assert!(!shop.dir.exists());
    assert_eq!(answer(Command::new(PROGRAM).output().unwrap()).0, 2);
}

#[test]
fn any_bytes() {
    let shop = shop();
    let key = b"a key\twith\n\xff\x01 -- all";
    let value = b"\xfe\n\tx \r\n";
    assert_eq!(shop.run(&[b"put", key, value]), (0, b"ok 1\n".to_vec()));
    assert_eq!(shop.run(&[b"put", b"--help", b""]), (0, b"ok 2\n".to_vec()));
    assert_eq!(shop.run(&[b"get", key]), (0, [&value[..], b"\n"].concat()));
    assert_eq!(shop.run(&[b"get", b"--help"]), (0, b"\n".to_vec()));
    let list = [b"--help\t\n", &key[..], b"\t", value, b"\n"].concat();
    assert_eq!(shop.run(&[b"scan"]), (0, list));
}

#[test]
fn the_biggest_sizes() {
    let shop = shop();
    let key = vec![b'k'; 1024];
    let value: Vec<u8> = (0..1_000_000u32).map(|i| (i % 251) as u8).collect();
    let value: Vec<u8> = value
        .into_iter()
        .map(|b| if b == b'\n' { 0 } else { b })
        .collect();
    let line = [b"put ", &key[..], b" ", &value, b"\n"].concat();
    let input = [&line[..], b"put b c\n"].concat();
    assert_eq!(shop.load(&input), (0, oks(1..=2).into()));
    assert_eq!(shop.run(&[b"get", &key]), (0, [&value[..], b"\n"].concat()));

    let one_more = [b"put a 1\nput ", &key[..], b" ", &value, b"x\nput d e\n"].concat();
    assert_eq!(shop.load(&one_more), (2, oks(3..=3).into()));
    let endless = vec![b'x'; 5_000_000];
    assert_eq!(shop.load(&endless), (2, vec![]));
    assert_eq!(shop.run(&[b"get", &key]), (0, [&value[..], b"\n"].concat()));
    assert_eq!(shop.say("get d"), (1, "".into()));
}

#[test]
fn lines_for_load() {
    let shop = shop();
    let input = b"put a 1\nput b  two  words \nput c \ndel a\ndel nothing\ncompact\nput d\ty x\r\nput e last";
    let expected = "ok 1\nok 2\nok 3\nok 4\nok 5\nok 5\nok 6\nok 7\n";
    assert_eq!(shop.load(input), (0, expected.into()));
    assert_eq!(
        shop.run(&[b"scan"]).1,
        b"b\t two  words \nc\t\nd\ty\tx\r\ne\tlast\n"
    );
}

#[test]
fn load_stops_at_a_wrong_line() {
    let long_del = format!("del {}", "k".repeat(1025));
    for wrong in [
        "",
        " ",
        "put",
        "put ",
        "put a",
        "put  a",
        "del",
        "del ",
        "del a b",
        "del a ",
        "get a",
        "compact ",
        "Put a b",
        " put a b",
        "compact\r",
        "put a b ttl 0",
        "put a b ttl 1000000001",
        "put a b ttl 99999999999999999999999",
        "put  b ttl 5",
        "del a ttl 5",
        &long_del,
    ] {
        let shop = shop();
        let input = format!("put x 1\nput y 2\n{wrong}\nput z 3\n");
        assert_eq!(
            shop.load(input.as_bytes()),
            (2, oks(1..=2).into()),
            "{wrong:?}"
        );
        assert_eq!(shop.say("scan"), ok("x\t1\ny\t2\n"), "{wrong:?}");
    }
}

#[test]
fn load_answers_before_it_waits() {
    let shop = shop();
    let mut child = shop
        .command(&[b"load"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut answers = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut next = || answers.next().unwrap().unwrap();
    // One line and the start of the next: the first one is answered all the same.
    stdin.write_all(b"put a 1\nput b").unwrap();
    assert_eq!(next(), "ok 1");
    // While it waits, others can read, write and compact.
    assert_eq!(shop.say("get a"), ok("1\n"));
    assert_eq!(shop.say("put a 2"), ok("ok 2\n"));
    stdin.write_all(b" 3\nput c 4\n").unwrap();
    assert_eq!((next(), next()), ("ok 3".into(), "ok 4".into()));
    assert_eq!(shop.say("compact"), ok("ok 4\n"));
    stdin.write_all(b"del c\ncompact\n").unwrap();
    assert_eq!((next(), next()), ("ok 5".into(), "ok 5".into()));
    drop(stdin);
    assert_eq!(child.wait().unwrap().code(), Some(0));
    assert_eq!(shop.say("scan"), ok("a\t2\nb\t3\n"));
}

/// From the second review: only a `compact` comes, and somebody else wrote since the last line.
#[test]
fn a_waiting_load_compacts_what_others_wrote() {
    let shop = shop();
    let mut child = shop
        .command(&[b"load"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut answers = BufReader::new(child.stdout.take().unwrap()).lines();
    stdin.write_all(b"put a 1\n").unwrap();
    assert_eq!(answers.next().unwrap().unwrap(), "ok 1");
    // After a compact the load still has the old file open, and the put is only in the new one.
    assert_eq!(shop.say("compact"), ok("ok 1\n"));
    assert_eq!(shop.say("put b 2"), ok("ok 2\n"));
    stdin.write_all(b"compact\n").unwrap();
    assert_eq!(answers.next().unwrap().unwrap(), "ok 2");
    assert_eq!(shop.say("get b"), ok("2\n"));
    drop(stdin);
    assert_eq!(child.wait().unwrap().code(), Some(0));
}

#[test]
fn many_at_once_lose_nothing() {
    let shop = shop();
    let numbers: Vec<u64> = thread::scope(|scope| {
        let writers: Vec<_> = (0..6)
            .map(|w| {
                let shop = &shop;
                scope.spawn(move || {
                    let mut numbers = Vec::new();
                    for i in 0..15 {
                        let (code, out) = if w == 0 {
                            shop.load(format!("put k{w}-{i} {i}\n").as_bytes())
                        } else {
                            shop.run(&[
                                b"put",
                                format!("k{w}-{i}").as_bytes(),
                                i.to_string().as_bytes(),
                            ])
                        };
                        assert_eq!(code, 0);
                        let out = String::from_utf8(out).unwrap();
                        numbers.push(out.trim()[3..].parse().unwrap());
                        if i % 5 == w % 5 {
                            assert_eq!(shop.say("compact").0, 0);
                        }
                        let i = i.to_string();
                        assert_eq!(shop.say(&format!("get k{w}-{i}")), ok(&format!("{i}\n")));
                    }
                    numbers
                })
            })
            .collect();
        writers
            .into_iter()
            .flat_map(|w| w.join().unwrap())
            .collect()
    });
    let mut sorted = numbers;
    sorted.sort();
    assert_eq!(sorted, (1..=90).collect::<Vec<u64>>());
    assert_eq!(shop.say("scan").1.lines().count(), 90);
}

#[test]
fn killed_at_any_moment() {
    let shop = shop();
    let mut promised = BTreeMap::new();
    let mut last = 0u64;
    for round in 0..25u64 {
        let mut child = shop
            .command(&[b"load"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let line = move |i: u64| match i % 50 {
            49 => "compact\n".to_string(),
            _ => format!("put key{} {round}-{i}\n", i % 37),
        };
        let feeder = thread::spawn(move || {
            for i in 0.. {
                if stdin.write_all(line(i).as_bytes()).is_err() {
                    return;
                }
            }
        });
        thread::sleep(Duration::from_millis(5 + round * 3));
        child.kill().unwrap();
        let mut out = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        child.wait().unwrap();
        feeder.join().unwrap();

        let whole = &out[..out.rfind('\n').map_or(0, |i| i + 1)];
        let answered = whole.lines().count() as u64;
        for (i, answer) in whole.lines().enumerate() {
            let line = line(i as u64);
            if let Some(put) = line.strip_prefix("put ") {
                last += 1;
                let (key, value) = put.trim_end().split_once(' ').unwrap();
                promised.insert(key.to_string(), value.to_string());
            }
            assert_eq!(answer, format!("ok {last}"));
        }
        // What was in work is there up to some line. The number of writes says up to which.
        let there: u64 = shop.say("compact").1.trim()[3..].parse().unwrap();
        assert!(there >= last, "{there} writes there, {last} promised");
        let mut i = answered;
        while last < there {
            let line = line(i);
            if let Some(put) = line.strip_prefix("put ") {
                last += 1;
                let (key, value) = put.trim_end().split_once(' ').unwrap();
                promised.insert(key.to_string(), value.to_string());
            }
            i += 1;
        }
        let expected: String = promised
            .iter()
            .map(|(k, v)| format!("{k}\t{v}\n"))
            .collect();
        assert_eq!(shop.say("scan"), ok(&expected), "round {round}");
    }
    assert!(last > 0, "it was always killed too early to test anything");
}

#[test]
fn damage_ends_with_3_and_changes_nothing() {
    let shop = shop();
    shop.load(b"put a 1\nput b 2\nput c 3\n");
    let mut bytes = fs::read(shop.data()).unwrap();
    let at = bytes.len() - 60;
    bytes[at] ^= 4;
    fs::write(shop.data(), &bytes).unwrap();
    for say in [
        "get a",
        "get x",
        "scan",
        "scan limit 1",
        "scan after x",
        "count",
        "count x",
        "put a 1",
        "del a",
        "compact",
        "load",
        "batch",
        "swap a 1 2",
        "swap a 2 1",
        "swap x 1 2",
    ] {
        assert_eq!(shop.say(say), (3, "".into()), "{say}");
        assert_eq!(fs::read(shop.data()).unwrap(), bytes);
    }
    fs::remove_file(shop.data()).unwrap();
    for say in ["get a", "scan", "count", "put a 1", "load", "swap a 1 2"] {
        assert_eq!(shop.say(say), (3, "".into()), "{say}");
    }
}

/// What `repair` prints, its exit code, and whether it says something to people.
fn repair(shop: &Shop) -> (i32, String, String) {
    let output = shop.command(&[b"repair"]).output().unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    let code = output.status.code().unwrap();
    (code, text(output.stdout), text(output.stderr))
}

/// Changes one byte where this text stands for the last time in the data file. Gives the whole damaged file.
fn damage(shop: &Shop, text: &str) -> Vec<u8> {
    let mut bytes = fs::read(shop.data()).unwrap();
    let at = bytes
        .windows(text.len())
        .rposition(|w| w == text.as_bytes());
    bytes[at.unwrap()] ^= 1;
    fs::write(shop.data(), &bytes).unwrap();
    bytes
}

fn names(shop: &Shop) -> Vec<String> {
    let files = fs::read_dir(&shop.dir).unwrap();
    let mut names: Vec<String> = files
        .map(|f| f.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// The user's example: ten writes, and the seventh is damaged.
#[test]
fn repair_keeps_what_is_before_the_damage() {
    let ways: [fn(&Shop); 2] = [
        |shop| {
            for i in 1..=10 {
                assert_eq!(shop.say(&format!("put k{} v-{i}", i % 3)).0, 0);
            }
        },
        |shop| {
            let lines: String = (1..=10)
                .map(|i| format!("put k{} v-{i}\n", i % 3))
                .collect();
            assert_eq!(shop.load(lines.as_bytes()), (0, oks(1..=10).into()));
        },
    ];
    for make in ways {
        let shop = shop();
        make(&shop);
        let fine = fs::read(shop.data()).unwrap();
        assert_eq!(repair(&shop), (0, "ok 10\n".into(), "".into()));
        assert_eq!(fs::read(shop.data()).unwrap(), fine);
        assert_eq!(names(&shop), ["minikv.data", "minikv.note"]);

        let mode = |name| {
            fs::metadata(shop.dir.join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        fs::set_permissions(shop.data(), fs::Permissions::from_mode(0o640)).unwrap();
        let first = damage(&shop, "v-7");
        assert_eq!(shop.say("get k1").0, 3);
        let (code, out, message) = repair(&shop);
        assert_eq!((code, out.as_str()), (0, "ok 6\n"));
        assert_eq!(message.lines().count(), 1);
        for part in ["writes from 7 to 10", "minikv.data.damaged-1"] {
            assert!(message.contains(part), "{message}");
        }
        assert_eq!(mode("minikv.data"), 0o640);
        assert_eq!(shop.say("scan"), ok("k0\tv-6\nk1\tv-4\nk2\tv-5\n"));
        assert_eq!(shop.say("put k1 again"), ok("ok 7\n"));
        assert_eq!(repair(&shop), (0, "ok 7\n".into(), "".into()));

        // Once more. What the first repair put away stays.
        let second = damage(&shop, "v-3");
        assert_eq!(repair(&shop).1, "ok 2\n");
        assert_eq!(shop.say("scan"), ok("k1\tv-1\nk2\tv-2\n"));
        assert_eq!(shop.say("compact"), ok("ok 2\n"));
        for (name, bytes) in [
            ("minikv.data.damaged-1", first),
            ("minikv.data.damaged-2", second),
        ] {
            assert_eq!(fs::read(shop.dir.join(name)).unwrap(), bytes);
        }
        assert_eq!(names(&shop).len(), 4);
    }
}

/// Each line of `load` counts for itself, also after a pause and after a `compact`.
#[test]
fn repair_goes_back_to_any_line() {
    let shop = shop();
    let mut child = shop
        .command(&[b"load"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut answers = BufReader::new(child.stdout.take().unwrap()).lines();
    for lines in [
        "put a 1\nput b 2\n",
        "put a 3\ncompact\nput a 4\nput b 5\n",
        "put a 6\nput a v-7\nput b 8\n",
    ] {
        stdin.write_all(lines.as_bytes()).unwrap();
        lines
            .lines()
            .for_each(|_| drop(answers.next().unwrap().unwrap()));
    }
    drop(stdin);
    assert_eq!(child.wait().unwrap().code(), Some(0));
    damage(&shop, "v-7");
    assert_eq!(repair(&shop).1, "ok 6\n");
    assert_eq!(shop.say("scan"), ok("a\t6\nb\t5\n"));
}

#[test]
fn repair_takes_a_batch_as_a_whole() {
    let shop = shop();
    shop.say("put a 1");
    assert_eq!(shop.batch(b"put b 2\nput c 3\nput d last\n"), ok("ok 4\n"));
    damage(&shop, "last");
    assert_eq!(repair(&shop).1, "ok 1\n");
    assert_eq!(shop.say("scan"), ok("a\t1\n"));
}

#[test]
fn where_repair_can_do_nothing() {
    let shop = shop();
    assert_eq!(shop.say("repair"), (3, "".into()));
    assert!(!shop.dir.exists());
    fs::create_dir(&shop.dir).unwrap();
    assert_eq!(shop.say("repair"), (3, "".into()));
    assert!(names(&shop).is_empty());
    assert_eq!(shop.say("repair now"), (2, "".into()));

    // What `compact` left is damaged itself.
    shop.load(b"put a 1\nput b two\ncompact\nput c 3\n");
    let bytes = damage(&shop, "two");
    assert_eq!(shop.say("repair"), (3, "".into()));
    assert_eq!(fs::read(shop.data()).unwrap(), bytes);
    assert_eq!(names(&shop), ["minikv.data", "minikv.note"]);
    fs::remove_file(shop.data()).unwrap();
    for command in [[b"repair".as_slice()], [b"scan"]] {
        let output = shop.command(&command).output().unwrap();
        assert_eq!(output.status.code(), Some(3));
        let message = String::from_utf8(output.stderr).unwrap();
        assert!(
            message.contains("backup") && !message.contains("repair"),
            "{message}"
        );
    }
    assert_eq!(names(&shop), ["minikv.note"]);
}

#[test]
fn repair_on_a_full_disk() {
    let shop = shop();
    let value = "v".repeat(10_000);
    for i in 1..=8 {
        shop.say(&format!("put k{i} {value}{i}"));
    }
    let bytes = damage(&shop, "v8");
    assert_eq!(answer(with_little_room(&shop.dir, "repair")), (3, vec![]));
    assert_eq!(fs::read(shop.data()).unwrap(), bytes);
    assert_eq!(names(&shop), ["minikv.data", "minikv.note"]);
    assert_eq!(repair(&shop).1, "ok 7\n");
}

/// A store and the place for its copy, which is in a folder of its own.
fn shop_and_copy() -> (Shop, Shop) {
    let (shop, mut copy) = (shop(), shop());
    fs::create_dir(&copy.dir).unwrap();
    copy.dir = copy.dir.join("monday");
    (shop, copy)
}

fn backup(shop: &Shop, copy: &Shop) -> (i32, String) {
    let (code, out) = shop.run(&[b"backup", copy.dir.as_os_str().as_bytes()]);
    (code, String::from_utf8(out).unwrap())
}

fn all_files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let files = fs::read_dir(dir).unwrap().map(|f| f.unwrap().path());
    files
        .map(|path| (path.clone(), fs::read(path).unwrap_or_default()))
        .collect()
}

/// The user's example, and what happens to both afterwards.
#[test]
fn a_backup() {
    let (shop, copy) = shop_and_copy();
    for i in 1..=8 {
        shop.say(&format!("put k{i} v{i}"));
    }
    shop.say("del k1");
    shop.say("put k2 soon ttl 2");
    let before = all_files(&shop.dir);
    assert_eq!(backup(&shop, &copy), ok("ok 10\n"));
    assert!(all_files(&shop.dir) == before);
    assert_eq!(copy.say("get k3"), ok("v3\n"));
    assert_eq!(copy.say("scan"), shop.say("scan"));
    assert_eq!(names(&copy), ["minikv.data", "minikv.note"]);
    // What isn't there any more isn't in the file either.
    let bytes = fs::read(copy.data()).unwrap();
    assert!(!bytes.windows(2).any(|w| w == b"v1") && bytes.windows(4).any(|w| w == b"soon"));

    // Not once more to the same place, and not to other things that are there.
    let first = all_files(&copy.dir);
    assert_eq!(backup(&shop, &copy), (3, "".into()));
    assert!(all_files(&copy.dir) == first);

    // Two stores that know nothing of each other.
    assert_eq!(copy.say("put k3 new"), ok("ok 11\n"));
    assert_eq!(copy.say("repair"), ok("ok 11\n"));
    assert_eq!(copy.say("compact"), ok("ok 11\n"));
    assert_eq!(shop.say("get k3"), ok("v3\n"));
    assert_eq!(shop.say("put k4 x"), ok("ok 11\n"));
    assert_eq!(copy.say("get k4"), ok("v4\n"));
    wait_for_change(&0, || copy.say("get k2").0);
    wait_for_change(&0, || shop.say("get k2").0);
    // A copy of the copy, and one of an empty store.
    let mut second = shop_and_copy().1;
    assert_eq!(backup(&copy, &second), ok("ok 11\n"));
    assert_eq!(second.say("scan"), copy.say("scan"));
    second.dir = second.dir.join("in/it");
    assert_eq!(second.batch(b""), ok("ok 0\n"));
    let third = shop_and_copy().1;
    assert_eq!(backup(&second, &third), ok("ok 0\n"));
    assert_eq!(third.say("put a 1"), ok("ok 1\n"));
}

#[test]
fn where_no_backup_goes() {
    let (shop, mut copy) = shop_and_copy();
    let place = copy.dir.parent().unwrap().to_path_buf();
    // From nothing, and from a folder without a store.
    assert_eq!(backup(&shop, &copy), (3, "".into()));
    fs::create_dir(&shop.dir).unwrap();
    assert_eq!(backup(&shop, &copy), (3, "".into()));
    assert_eq!(shop.say("backup"), (2, "".into()));
    assert_eq!(shop.run(&[b"backup", b""]), (2, vec![]));

    shop.say("put a one");
    let store = all_files(&shop.dir);
    let there = place.join("there");
    // An empty folder, a file, a link to nowhere, and the store itself.
    fs::create_dir(&there).unwrap();
    fs::write(place.join("file"), "mine").unwrap();
    std::os::unix::fs::symlink("nowhere", place.join("link")).unwrap();
    std::os::unix::fs::symlink(&shop.dir, place.join("store")).unwrap();
    let before = all_files(&place);
    let targets = [
        there.clone(),
        there.join("."),
        there.join(".."),
        place.join("file"),
        place.join("file/monday"),
        place.join("link"),
        place.join("store"),
        place.join("store/monday"),
        place.join("not/mounted"),
        shop.dir.clone(),
        shop.dir.join("monday"),
        shop.dir.join("../shop/monday/"),
        PathBuf::from("/"),
    ];
    for target in targets {
        copy.dir = target;
        assert_eq!(backup(&shop, &copy), (3, "".into()), "{:?}", copy.dir);
        assert!(all_files(&place) == before && all_files(&shop.dir) == store);
        assert_eq!(fs::read_dir(&there).unwrap().count(), 0);
    }

    // From a damaged store.
    copy.dir = place.join("monday");
    damage(&shop, "one");
    assert_eq!(backup(&shop, &copy), (3, "".into()));
    assert!(all_files(&place) == before);

    // The longest name, and a place that is given from here.
    let shop = shop_and_copy().0;
    shop.say("put a 1");
    let long = "x".repeat(255);
    let mut command = shop.command(&[b"backup", long.as_bytes()]);
    assert_eq!(answer(command.current_dir(&place).output().unwrap()).0, 0);
    copy.dir = place.join(long);
    assert_eq!(copy.say("get a"), ok("1\n"));
}

/// The copy is never more open than the store, and everybody who could use the store can use the copy.
#[test]
fn a_backup_keeps_the_rights() {
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let set = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    for (above, folder, data, folder_of_copy, data_of_copy) in [
        (0o755, 0o755, 0o644, 0o755, 0o644),
        (0o755, 0o750, 0o640, 0o750, 0o640),
        (0o755, 0o700, 0o600, 0o700, 0o600),
        // Nobody else gets to the store, though its own rights are open.
        (0o700, 0o755, 0o644, 0o700, 0o600),
        // The copy can be used also if the store is only for reading.
        (0o755, 0o555, 0o444, 0o755, 0o644),
    ] {
        let (shop, copy) = shop_and_copy();
        shop.say("put a 1");
        set(&shop.data(), data);
        set(&shop.dir, folder);
        set(shop.dir.parent().unwrap(), above);
        assert_eq!(backup(&shop, &copy), ok("ok 1\n"));
        assert_eq!(mode(&copy.dir), folder_of_copy, "{above:o} {folder:o}");
        assert_eq!(mode(&copy.data()), data_of_copy, "{above:o} {data:o}");
        set(&shop.dir, 0o755);
    }
}

/// Is what is there under the name of the copy the whole copy, or nothing?
fn is_whole_or_not_there(copy: &Shop, list: &str) -> bool {
    if !copy.dir.exists() {
        return false;
    }
    assert_eq!(copy.say("scan"), ok(list));
    true
}

/// `backup` is killed at each of its calls to the system, or that call fails.
#[test]
fn a_backup_that_is_stopped() {
    let (shop, copy) = shop_and_copy();
    let place = copy.dir.parent().unwrap().to_path_buf();
    shop.load(b"put a 1\nput b 2\ndel a\n");
    let store = all_files(&shop.dir);
    let calls =
        "mkdir,openat,pwrite64,fsync,fdatasync,rename,ftruncate,fchmod,fchown,pread64,close";
    let run = |how: &str, number: usize| {
        let output = Command::new("strace")
            .args(["-f", "-o", "/dev/null", "-e", &format!("trace={calls}")])
            .args(["-e", &format!("inject={calls}:{how}:when={number}")])
            .args([
                Path::new(PROGRAM),
                &shop.dir,
                Path::new("backup"),
                &copy.dir,
            ])
            .output();
        output.ok().map(|o| (o.status.code(), o.stdout))
    };
    if run("error=EIO", 10_000).is_none_or(|(code, _)| code != Some(0)) {
        eprintln!("strace doesn't work here, so a stopped backup was NOT tested");
        return;
    }
    fs::remove_dir_all(&copy.dir).unwrap();
    for how in ["signal=KILL", "error=ENOSPC", "error=EIO"] {
        let (mut stopped, mut whole) = (0, 0);
        for number in 1.. {
            let (code, out) = run(how, number).unwrap();
            let there = is_whole_or_not_there(&copy, "b\t2\n");
            assert_eq!(code == Some(0), out == b"ok 3\n", "{how} {number}");
            assert!(there || code != Some(0), "{how} {number}: ok, but no copy");
            assert!(all_files(&shop.dir) == store);
            let left = fs::read_dir(&place).unwrap().map(|f| f.unwrap().path());
            for left in left.filter(|path| *path != copy.dir).collect::<Vec<_>>() {
                assert!(how.contains("KILL"), "{how} {number} left {left:?}");
                assert_eq!(left.file_name().unwrap(), "minikv-unfinished-1");
                // No half copy looks like a good one there either.
                let left = Shop {
                    _temp: tempfile::tempdir().unwrap(),
                    dir: left,
                };
                if !names(&left).is_empty() && names(&left) != ["minikv.data", "minikv.note"] {
                    assert_eq!(left.say("scan"), (3, "".into()), "{how} {number}");
                }
                fs::remove_dir_all(&left.dir).unwrap();
            }
            (stopped, whole) = (stopped + !there as usize, whole + there as usize);
            if there {
                fs::remove_dir_all(&copy.dir).unwrap();
            }
            // Behind the last call, nothing happens any more.
            if number > 100 && code == Some(0) {
                break;
            }
        }
        assert!(stopped > 15 && whole > 0, "{how}: {stopped} and {whole}");
    }
}

/// Others go on with the store while a big copy is written, and nobody waits for it.
#[test]
fn a_backup_holds_nobody_up() {
    let (shop, copy) = shop_and_copy();
    let value = "x".repeat(1000);
    let lines: String = (0..20_000)
        .map(|i| format!("put key{i} {value}\n"))
        .collect();
    shop.load(lines.as_bytes());
    let count = 20;
    thread::scope(|scope| {
        let writer = scope.spawn(|| {
            for i in 1..=count {
                assert_eq!(
                    shop.say(&format!("put key{i} {i}")).1,
                    format!("ok {}\n", 20_000 + i)
                );
                if i % 7 == 0 {
                    assert_eq!(shop.say("compact").0, 0);
                }
            }
        });
        let mut copies = Vec::new();
        for number in 0.. {
            let there = Shop {
                _temp: tempfile::tempdir().unwrap(),
                dir: copy.dir.with_file_name(format!("copy{number}")),
            };
            let (code, out) = backup(&shop, &there);
            assert_eq!(code, 0);
            let last: usize = out.trim_start_matches("ok ").trim().parse().unwrap();
            copies.push((there, last - 20_000));
            if writer.is_finished() {
                break;
            }
        }
        for (copy, last) in copies {
            // Exactly the first ones are there.
            let new = |i: usize| copy.say(&format!("get key{i}")).1.len() < 10;
            assert!(last == 0 || new(last));
            assert!(last == count || !new(last + 1));
        }
    });
    assert_eq!(shop.say("get key20"), ok("20\n"));
}

/// Somebody makes something under the name while the copy is written.
#[test]
fn a_backup_replaces_nothing_at_the_last_moment() {
    use minikv::{backup::Place, folder::RealFolder, store};
    let (shop, copy) = shop_and_copy();
    shop.say("put a 1");
    let folder = RealFolder::open(shop.dir.as_os_str()).unwrap().unwrap();
    let list = store::list(&folder).unwrap().unwrap();
    let place = || Place::find(shop.dir.as_os_str(), copy.dir.as_os_str()).unwrap();
    let only_one = || {
        let all = fs::read_dir(copy.dir.parent().unwrap()).unwrap();
        assert_eq!(all.count(), 1);
    };

    let first = place();
    fs::create_dir(&copy.dir).unwrap();
    assert!(first.fill(&list).is_err());
    assert!(names(&copy).is_empty());
    only_one();
    fs::remove_dir(&copy.dir).unwrap();

    let first = place();
    fs::write(&copy.dir, "mine").unwrap();
    assert!(first.fill(&list).is_err());
    assert_eq!(fs::read(&copy.dir).unwrap(), b"mine");
    only_one();
    fs::remove_file(&copy.dir).unwrap();

    place().fill(&list).unwrap();
    assert_eq!(copy.say("get a"), ok("1\n"));
    only_one();
}

/// Only one of two can have the name.
#[test]
fn two_backups_to_one_place() {
    let (shop, copy) = shop_and_copy();
    shop.say("put a 1");
    for _ in 0..20 {
        let done: Vec<i32> = thread::scope(|scope| {
            let all: Vec<_> = (0..4)
                .map(|_| scope.spawn(|| backup(&shop, &copy).0))
                .collect();
            all.into_iter().map(|one| one.join().unwrap()).collect()
        });
        assert_eq!(
            done.iter().filter(|code| **code == 0).count(),
            1,
            "{done:?}"
        );
        assert_eq!(copy.say("get a"), ok("1\n"));
        assert_eq!(fs::read_dir(copy.dir.parent().unwrap()).unwrap().count(), 1);
        fs::remove_dir_all(&copy.dir).unwrap();
    }
}

#[test]
fn a_backup_on_a_full_disk() {
    let (shop, copy) = shop_and_copy();
    shop.load(format!("put a {}\n", "v".repeat(50_000)).as_bytes());
    let command = format!("backup {}", copy.dir.display());
    assert_eq!(answer(with_little_room(&shop.dir, &command)), (3, vec![]));
    assert_eq!(fs::read_dir(copy.dir.parent().unwrap()).unwrap().count(), 0);
}

#[test]
fn a_file_where_the_folder_should_be() {
    let shop = shop();
    fs::write(&shop.dir, "mine").unwrap();
    for say in [
        "get a",
        "scan",
        "count",
        "put a 1",
        "load",
        "swap a 1 2",
        "repair",
    ] {
        assert_eq!(shop.say(say), (3, "".into()), "{say}");
    }
    assert_eq!(fs::read_to_string(&shop.dir).unwrap(), "mine");
}

#[test]
fn compact_makes_the_file_small() {
    let shop = shop();
    // Not so much that the store makes itself small.
    let puts: String = (0..15_000).map(|i| format!("put k{i} {i}\n")).collect();
    let dels: String = (10..15_000).map(|i| format!("del k{i}\n")).collect();
    assert_eq!(shop.load(puts.as_bytes()).0, 0);
    assert_eq!(shop.load(dels.as_bytes()).0, 0);
    let before = fs::metadata(shop.data()).unwrap().len();
    let list = shop.say("scan");
    assert_eq!(shop.say("compact"), ok("ok 29990\n"));
    let after = fs::metadata(shop.data()).unwrap().len();
    assert!(before > 400_000 && after < 14_000, "{before} to {after}");
    assert_eq!(shop.say("scan"), list);
    assert_eq!(fs::read_dir(&shop.dir).unwrap().count(), 2);
}

/// Runs a line of bash with `$MINIKV` and `$S`, the store. `None` if it hangs.
fn bash(shop: &Shop, line: &str) -> Option<String> {
    let output = Command::new("timeout")
        .args(["20", "bash", "-c", line])
        .env("MINIKV", PROGRAM)
        .env("S", &shop.dir)
        .output()
        .unwrap();
    let hangs = output.status.code() == Some(124);
    (!hangs).then(|| String::from_utf8(output.stdout).unwrap())
}

/// From the first review: whoever reads our output may use the same store before reading on. The
/// output is longer here than what a pipe holds, so nobody may print while holding the lock.
#[test]
fn a_reader_of_the_output_can_use_the_store() {
    let shop = shop();
    let lines: String = (0..9000)
        .map(|i| format!("put key{i} value-of-{i}\n"))
        .collect();
    assert_eq!(shop.load(lines.as_bytes()).0, 0);
    // The list shows one state, though somebody changes and compacts the store meanwhile.
    let list = shop.say("scan").1;
    assert_eq!(shop.say("count").1, format!("{}\n", list.lines().count()));
    let line = r#""$MINIKV" "$S" scan | (read -r first; echo "$first"
        "$MINIKV" "$S" put zzz new >&2; "$MINIKV" "$S" compact >&2; "$MINIKV" "$S" put key1 new >&2; cat)"#;
    assert_eq!(bash(&shop, line).as_deref(), Some(&list[..]));
    let line =
        r#""$MINIKV" "$S" scan | cut -f1 | sed 's/^/del /' | "$MINIKV" "$S" load | tail -n 1"#;
    assert_eq!(bash(&shop, line).as_deref(), Some("ok 18003\n"));
    assert_eq!(shop.say("scan"), ok(""));

    let big = "x".repeat(500_000);
    shop.load(format!("put big {big}").as_bytes());
    let line = r#"(printf 'put big2 '; "$MINIKV" "$S" get big) | "$MINIKV" "$S" load"#;
    assert_eq!(bash(&shop, line).as_deref(), Some("ok 18005\n"));
    assert_eq!(shop.say("get big2"), ok(&format!("{big}\n")));

    let line = r#"(yes 'del a' | head -n 10900; echo compact) | "$MINIKV" "$S" load |
        (read -r x; "$MINIKV" "$S" get none; cat) | tail -n 1"#;
    assert_eq!(bash(&shop, line).as_deref(), Some("ok 28905\n"));

    // The ok of a single put, too: here the pipe is full before it.
    let line = r#"(head -c 65536 /dev/zero; "$MINIKV" "$S" put c 1) |
        (sleep 1; "$MINIKV" "$S" get c; cat | tr -d '\0')"#;
    assert_eq!(bash(&shop, line).as_deref(), Some("1\nok 28906\n"));
}

#[test]
fn compact_keeps_the_rights_of_the_file() {
    let shop = shop();
    shop.say("put a 1");
    for mode in [0o600, 0o664, 0o640] {
        fs::set_permissions(shop.data(), fs::Permissions::from_mode(mode)).unwrap();
        assert_eq!(shop.say("compact").0, 0);
        let now = fs::metadata(shop.data()).unwrap().permissions().mode();
        assert_eq!(now & 0o7777, mode);
    }
}

/// The simulated disk can't say whether the real program syncs. `strace` can, where it is installed.
#[test]
fn every_sync_comes_before_the_ok() {
    let probe = Command::new("strace")
        .args(["-o", "/dev/null", "true"])
        .output();
    if !probe.is_ok_and(|p| p.status.success()) {
        eprintln!("strace doesn't work here, so the order of syncs was NOT tested");
        return;
    }
    let shop = shop();
    let steps = |say: &str| -> Vec<String> {
        let trace = shop.dir.with_extension("trace");
        let status = Command::new("strace")
            .args([
                "-y",
                "-e",
                "trace=pwrite64,fsync,fdatasync,rename,link,linkat,unlink,write",
                "-o",
            ])
            .arg(&trace)
            .arg(PROGRAM)
            .arg(&shop.dir)
            .args(say.split(' '))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        let mut steps: Vec<String> = Vec::new();
        for line in fs::read_to_string(trace).unwrap().lines() {
            let call = line.split('(').next().unwrap();
            let path = line.split(['<', '>']).nth(1).unwrap_or("");
            let step = match (call, path.rsplit('/').next().unwrap()) {
                ("pwrite64", file) => format!("write {file}"),
                ("fsync" | "fdatasync", file) => format!("sync {file}"),
                ("rename", _) => "rename".into(),
                ("link" | "linkat", _) => "link".into(),
                ("unlink", _) => "unlink".into(),
                ("write", _) => "ok".into(),
                _ => continue,
            };
            if steps.last() != Some(&step) {
                steps.push(step);
            }
        }
        steps
    };
    let above = shop
        .dir
        .parent()
        .unwrap()
        .file_name()
        .unwrap()
        .to_str()
        .unwrap();
    let above = format!("sync {above}");

    let first = steps("put a 1");
    let start = [
        "write minikv.data.new",
        "sync minikv.data.new",
        "rename",
        "sync shop",
        &above,
    ];
    assert_eq!(first[..5], start);
    let change = [
        "write minikv.data",
        "sync minikv.data",
        "write minikv.data",
        "sync minikv.data",
        "ok",
    ];
    let note = ["write minikv.note", "sync minikv.note", "sync shop"];
    assert_eq!(first[first.len() - 8..], [&note[..], &change].concat());
    assert_eq!(steps("put a 2"), change);
    assert_eq!(steps("swap a 2 3"), change);
    let compact = [
        "write minikv.data.new",
        "sync minikv.data.new",
        "rename",
        "sync shop",
        "ok",
    ];
    assert_eq!(steps("compact"), compact);
    assert_eq!(steps("del a"), [&["sync shop"][..], &change].concat());
    // A batch without lines says ok for the write before it, so it makes sure of that one.
    assert_eq!(
        steps("batch"),
        ["write minikv.data", "sync minikv.data", "ok"]
    );
    let copy = format!("backup {}-copy", shop.dir.display());
    let backup = [
        "sync minikv.data",
        "write minikv.note",
        "sync minikv.note",
        "sync minikv-unfinished-1",
        "write minikv.data.new",
        "sync minikv.data.new",
        "rename",
        "sync minikv-unfinished-1",
        "sync minikv.data",
        "sync minikv-unfinished-1",
        "rename",
        &above,
    ];
    let steps_of_backup = steps(&copy);
    assert_eq!(steps_of_backup[..12], backup);
    assert_eq!(steps_of_backup.last().unwrap(), "ok");
    damage(&shop, "a");
    let steps_of_repair = steps("repair");
    let repair = [
        "link",
        "write minikv.data.repaired",
        "sync minikv.data.repaired",
        "unlink",
        "sync shop",
        "rename",
        "sync shop",
        &above,
    ];
    assert_eq!(steps_of_repair[..8], repair);
    assert_eq!(steps("repair"), ["sync minikv.data", "sync shop", "ok"]);
}

/// A limit on the size of files acts like a full disk.
fn with_little_room(dir: &Path, command: &str) -> Output {
    Command::new("bash")
        .arg("-c")
        .arg(format!(
            "trap '' XFSZ; ulimit -f 40; exec {PROGRAM} \"$0\" {command}"
        ))
        .arg(dir)
        .output()
        .unwrap()
}

#[test]
fn a_full_disk() {
    let shop = shop();
    let value = "v".repeat(3000);
    let mut stored = 0;
    loop {
        let out = with_little_room(&shop.dir, &format!("put key{stored:03} {value}"));
        let (code, text) = answer(out);
        if code == 3 {
            assert!(text.is_empty());
            break;
        }
        stored += 1;
        assert_eq!(text, format!("ok {stored}\n").as_bytes());
        assert!(stored < 20);
    }
    assert!(stored > 5);
    assert_eq!(shop.say("scan").1.lines().count(), stored);
    // Small changes still fit.
    assert_eq!(answer(with_little_room(&shop.dir, "del key000")).0, 0);
    assert_eq!(shop.say("get key000").0, 1);
    assert_eq!(
        shop.say(&format!("get key{:03}", stored - 1)),
        ok(&format!("{value}\n"))
    );
}

#[test]
fn an_answer_that_cannot_be_printed_is_no_success() {
    let shop = shop();
    shop.say("put a 1");
    for say in ["get a", "scan", "count", "put b 2"] {
        let full = fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap();
        let args: Vec<&[u8]> = say.split(' ').map(str::as_bytes).collect();
        let output = shop.command(&args).stdout(full).output().unwrap();
        assert_eq!(answer(output).0, 3, "{say}");
    }
}

#[test]
fn a_hundred_thousand_keys() {
    let shop = shop();
    let lines: String = (0..100_000u32)
        .map(|i| format!("put key{:06} value {i}\n", i.wrapping_mul(7919) % 100_000))
        .collect();
    let (code, out) = shop.load(lines.as_bytes());
    assert_eq!((code, out), (0, oks(1..=100_000).into()));
    assert_eq!(shop.say("get key007919"), ok("value 1\n"));
    let list = shop.say("scan").1;
    assert_eq!(shop.say("count").1, format!("{}\n", list.lines().count()));
    let keys: Vec<&str> = list
        .lines()
        .map(|l| l.split('\t').next().unwrap())
        .collect();
    assert_eq!(keys.len(), 100_000);
    assert!(keys.windows(2).all(|w| w[0] < w[1]));
}

/// Runs `ask` until it says something else than `first`, and gives that and when it happened.
fn wait_for_change<T: PartialEq>(first: &T, ask: impl Fn() -> T) -> (T, Instant) {
    let start = Instant::now();
    loop {
        let now = ask();
        if now != *first {
            return (now, Instant::now());
        }
        assert!(start.elapsed() < Duration::from_secs(20), "nothing changes");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_key_that_ends_by_itself() {
    let shop = shop();
    assert_eq!(shop.say("put session old"), ok("ok 1\n"));
    assert_eq!(shop.say("put z 1 ttl 1000000000"), ok("ok 2\n"));
    let before = Instant::now();
    assert_eq!(shop.say("put session anna ttl 2"), ok("ok 3\n"));
    let after = Instant::now();
    assert_eq!(shop.say("scan"), ok("session\tanna\nz\t1\n"));
    // The end stays the same behind a compact.
    assert_eq!(shop.say("compact"), ok("ok 3\n"));
    let (gone, at) = wait_for_change(&ok("anna\n"), || shop.say("get session"));
    assert_eq!(gone, (1, "".into()));
    assert!(at - before >= Duration::from_secs(2), "too early");
    assert!(at - after < Duration::from_secs(4), "too late");
    assert_eq!(shop.say("scan"), ok("z\t1\n"));
    assert_eq!(shop.say("del session"), ok("ok 4\n"));
    assert_eq!(shop.say("compact"), ok("ok 4\n"));
}

#[test]
fn the_last_put_says_when_a_key_ends() {
    let shop = shop();
    let input =
        b"put a 1 ttl 1\nput a 2\nput bread 1\nput bread 2 ttl 1\nput c 1 ttl 1\nput c 2 ttl 900\n";
    assert_eq!(shop.load(input), (0, oks(1..=6).into()));
    let first = shop.say("scan");
    assert_eq!(first, ok("a\t2\nbread\t2\nc\t2\n"));
    let left = ok("a\t2\nc\t2\n");
    assert_eq!(wait_for_change(&first, || shop.say("scan")).0, left);
    // What has ended takes no more room.
    let before = fs::metadata(shop.data()).unwrap().len();
    assert_eq!(shop.say("compact"), ok("ok 6\n"));
    assert!(fs::metadata(shop.data()).unwrap().len() < before);
    assert_eq!(shop.say("scan"), left);
    // One letter alone could be part of a checksum.
    let bytes = fs::read(shop.data()).unwrap();
    assert!(!bytes.windows(5).any(|part| part == b"bread"));
}

#[test]
fn lines_with_a_time() {
    let shop = shop();
    let lines: &[(&str, &str)] = &[
        ("put a 1 ttl 60", "a\t1\n"),
        ("put b two  words  ttl 0000000060", "b\ttwo  words \n"),
        ("put c  ttl 1000000000", "c\t\n"),
        // Nothing in front of ttl, not even a space: that is the value, as before.
        ("put d ttl 60", "d\tttl 60\n"),
        ("put e ttl 0", "e\tttl 0\n"),
        ("put f x ttl 60 ", "f\tx ttl 60 \n"),
        ("put g x ttl 60 y", "g\tx ttl 60 y\n"),
        ("put h xttl 60", "h\txttl 60\n"),
        ("put i x TTL 60", "i\tx TTL 60\n"),
        ("put j x ttl", "j\tx ttl\n"),
        ("put k x ttl 5 ttl 60", "k\tx ttl 5\n"),
        // No digits, no time.
        ("put l x ttl 5s", "l\tx ttl 5s\n"),
        ("put m x ttl -5", "m\tx ttl -5\n"),
        ("put n x ttl +5", "n\tx ttl +5\n"),
        ("put o x ttl ", "o\tx ttl \n"),
        ("put p x ttl 5\r", "p\tx ttl 5\r\n"),
        ("put q  ttl docs", "q\t ttl docs\n"),
        ("put r x ttl \u{665}", "r\tx ttl \u{665}\n"),
        ("put ttl ttl ttl 60", "ttl\tttl\n"),
    ];
    let input: Vec<&str> = lines.iter().map(|l| l.0).collect();
    let answers = oks(1..=lines.len() as u64);
    assert_eq!(shop.load(input.join("\n").as_bytes()), (0, answers.into()));
    let list: String = lines.iter().map(|l| l.1).collect();
    assert_eq!(shop.say("scan"), ok(&list));
    // As a command, a value can be anything.
    shop.run(&[b"put", b"a", b"x ttl 1"]);
    assert_eq!(shop.say("get a"), ok("x ttl 1\n"));
}

/// The start of a line that is too long can look like a right line.
#[test]
fn the_longest_lines_with_a_time() {
    let shop = shop();
    let line = |value: usize, seconds: &str| {
        let (key, value) = ("k".repeat(1024), "v".repeat(value));
        format!("put {key} {value} ttl {seconds}\nput z 1\n")
    };
    let longest = line(1_000_000, "1000000000");
    assert_eq!(shop.load(longest.as_bytes()), (0, oks(1..=2).into()));
    for wrong in [
        line(1_000_001, "5"),
        line(1_000_000, "10000000000"),
        line(1_000_000, "00000000005"),
        line(1_000_000, &("0".repeat(3_000_000) + "5")),
    ] {
        assert_eq!(shop.load(wrong.as_bytes()), (2, vec![]));
    }
    assert_eq!(shop.say("compact"), ok("ok 2\n"));
}

/// `tests/stores/before-ends.data` was written by the program as it was before keys could end.
#[test]
fn a_store_from_before_keeps_working() {
    let shop = shop();
    fs::create_dir(&shop.dir).unwrap();
    fs::write(shop.data(), include_bytes!("stores/before-ends.data")).unwrap();
    let list = "eggs\t6\nnote\tsee ttl 60\ntea\t\n";
    assert_eq!(shop.say("scan"), ok(list));
    assert_eq!(shop.say("get milk"), (1, "".into()));
    assert_eq!(shop.say("put session anna ttl 900"), ok("ok 9\n"));
    assert_eq!(shop.say("compact"), ok("ok 9\n"));
    let list = "eggs\t6\nnote\tsee ttl 60\nsession\tanna\ntea\t\n";
    assert_eq!(shop.say("scan"), ok(list));
}

#[test]
fn a_batch() {
    let shop = shop();
    assert_eq!(shop.say("put old:7 anna"), ok("ok 1\n"));
    assert_eq!(shop.batch(b"del old:7\nput new:7 anna\n"), ok("ok 3\n"));
    assert_eq!(shop.say("scan"), ok("new:7\tanna\n"));
    // The later line counts, and the last one needs no line break.
    let input = b"put a 1\ndel a\nput b 1\nput a two  words\ndel b\nput c x ttl 900\nput d  ttl 5s";
    assert_eq!(shop.batch(input), ok("ok 10\n"));
    let list = "a\ttwo  words\nc\tx\nd\t ttl 5s\nnew:7\tanna\n";
    assert_eq!(shop.say("scan"), ok(list));
    assert_eq!(shop.batch(b""), ok("ok 10\n"));
    assert_eq!(shop.say("scan"), ok(list));
    assert_eq!(shop.say("put e 1"), ok("ok 11\n"));
}

#[test]
fn a_batch_with_a_wrong_line_does_nothing() {
    let long_put = format!("put {} 1", "k".repeat(1025));
    let long_value = format!("put k {}", "v".repeat(1_000_001));
    for wrong in [
        "",
        "compact",
        "put a",
        "del a b",
        "put a 1 ttl 0",
        "get a",
        "put a 1\0\nx",
        &long_put,
        &long_value,
    ] {
        let shop = shop();
        for input in [
            format!("{wrong}\nput x 1\n"),
            format!("put x 1\ndel y\n{wrong}\nput z 3\n"),
            format!("put x 1\n{wrong}\n"),
        ] {
            assert_eq!(shop.batch(input.as_bytes()), (2, "".into()));
            assert!(!shop.dir.exists());
        }
        shop.say("put y 1");
        let bytes = fs::read(shop.data()).unwrap();
        let input = format!("put x 1\ndel y\n{wrong}\n");
        assert_eq!(shop.batch(input.as_bytes()), (2, "".into()));
        assert_eq!(fs::read(shop.data()).unwrap(), bytes);
    }
}

#[test]
fn a_big_batch() {
    let shop = shop();
    // Far more than what load writes together.
    let value = "v".repeat(990);
    let lines: String = (0..20_000)
        .map(|i| format!("put key{i:05} {value}\n"))
        .collect();
    assert_eq!(shop.batch(lines.as_bytes()), ok("ok 20000\n"));
    assert_eq!(shop.say("scan").1.len(), 20_000 * 1000);
    // All of it is one group, behind the one that the file was made with.
    let head = fs::read(shop.data()).unwrap();
    let groups = [PAGE, 2 * PAGE].map(|at| State::from_bytes(&head[at as usize..][..STATE_LEN]));
    assert_eq!(groups.map(|state| state.unwrap().groups), [2, 1]);
    // Too many lines, and too many bytes.
    let lines = "del key00001\n".repeat(1_000_001);
    assert_eq!(shop.batch(lines.as_bytes()), (2, "".into()));
    let line = format!("put key00001 {}\n", "x".repeat(1_000_000));
    assert_eq!(shop.batch(line.repeat(100).as_bytes()), (2, "".into()));
    assert_eq!(shop.say("get key00001"), ok(&format!("{value}\n")));
    assert_eq!(shop.say("compact"), ok("ok 20000\n"));
}

#[test]
fn a_batch_waits_for_its_end_and_holds_nobody_up() {
    let shop = shop();
    shop.say("put a 1");
    let mut child = shop
        .command(&[b"batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"put a 2\nput b 2\n").unwrap();
    thread::sleep(Duration::from_millis(200));
    assert_eq!(shop.say("scan"), ok("a\t1\n"));
    assert_eq!(shop.say("put a 3"), ok("ok 2\n"));
    assert_eq!(shop.say("compact"), ok("ok 2\n"));
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert_eq!(answer(output), (0, b"ok 4\n".to_vec()));
    assert_eq!(shop.say("scan"), ok("a\t2\nb\t2\n"));
}

/// Every batch gives all twenty keys the same value. So whoever looks must find one value only, while
/// batches are written, and after they are killed.
#[test]
fn a_batch_is_there_whole_or_not_at_all() {
    let shop = shop();
    let lines = |value: u64| -> String {
        let value = format!("{value}-{}", "x".repeat(20_000));
        (0..20).map(|k| format!("put key{k} {value}\n")).collect()
    };
    let value = || -> u64 {
        let list = shop.say("scan").1;
        let values: Vec<&str> = list
            .lines()
            .map(|l| l.split_once('\t').unwrap().1)
            .collect();
        assert_eq!(values.len(), 20);
        assert!(values.iter().all(|v| *v == values[0]), "a batch in part");
        values[0].split('-').next().unwrap().parse().unwrap()
    };
    assert_eq!(shop.batch(lines(0).as_bytes()), ok("ok 20\n"));

    let (mut there, mut killed, mut made) = (0, 0, 0);
    for round in 1..=60u64 {
        let mut child = shop
            .command(&[b"batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(lines(round).as_bytes())
            .unwrap();
        if round % 3 == 0 {
            value();
        } else {
            thread::sleep(Duration::from_micros(round * 100));
        }
        child.kill().unwrap();
        let output = child.wait_with_output().unwrap();
        let now = value();
        assert!(now == there || now == round);
        if !output.stdout.is_empty() {
            assert_eq!(now, round, "it said ok");
        }
        if now == round {
            made += 1;
        } else {
            killed += 1;
        }
        there = now;
    }
    eprintln!("{made} batches made, {killed} killed before");
    thread::scope(|scope| {
        let writer = scope.spawn(|| {
            for round in 100..130 {
                assert_eq!(shop.batch(lines(round).as_bytes()).0, 0);
            }
        });
        let mut last = 0;
        while !writer.is_finished() {
            let now = value();
            assert!(now >= last || last < 100);
            last = now;
        }
    });
    assert_eq!(value(), 129);
}

#[test]
fn a_batch_on_a_full_disk() {
    let shop = shop();
    shop.say("put a 1");
    let lines: String = (0..30)
        .map(|i| format!("put key{i} {}\n", "v".repeat(1000)))
        .collect();
    let input = shop.dir.with_extension("lines");
    fs::write(&input, format!("del a\n{lines}")).unwrap();
    let out = with_little_room(&shop.dir, &format!("batch < {}", input.display()));
    assert_eq!(answer(out), (3, vec![]));
    assert_eq!(shop.say("scan"), ok("a\t1\n"));
    assert_eq!(shop.say("put b 2"), ok("ok 2\n"));
}

/// The bytes of all files in the folder.
fn folder_size(shop: &Shop) -> u64 {
    let files = fs::read_dir(&shop.dir).into_iter().flatten().flatten();
    // One may be gone before we ask for its size.
    files
        .filter_map(|f| f.metadata().ok())
        .map(|m| m.len())
        .sum()
}

/// How big does the folder get while `work` runs?
fn biggest_while(shop: &Shop, work: impl FnOnce()) -> u64 {
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        let watcher = scope.spawn(|| {
            let mut biggest = 0;
            while !done.load(Ordering::Relaxed) {
                biggest = biggest.max(folder_size(shop));
                thread::sleep(Duration::from_micros(200));
            }
            biggest
        });
        work();
        done.store(true, Ordering::Relaxed);
        watcher.join().unwrap()
    })
}

/// The user's example: the same 1 MB is overwritten all day long, and nobody says `compact`.
#[test]
fn the_folder_stays_small_by_itself() {
    let value = |round: usize| format!("{round}-{}", "x".repeat(100_000));
    let lines = |round: usize| -> String {
        let value = value(round);
        (0..10).map(|k| format!("put key{k} {value}\n")).collect()
    };
    let list = |round: usize| -> String {
        let value = value(round);
        (0..10).map(|k| format!("key{k}\t{value}\n")).collect()
    };

    let shop = shop();
    let biggest = biggest_while(&shop, || {
        for i in 0..200 {
            let put = shop.say(&format!("put key{} {}", i % 10, value(i / 10)));
            assert_eq!(put, ok(&format!("ok {}\n", i + 1)));
        }
    });
    assert!(biggest < 8_000_000, "put: {biggest}");
    assert!(shop.say("scan") == ok(&list(19)));

    let biggest = biggest_while(&shop, || {
        for round in 20..40 {
            let answer = ok(&format!("ok {}\n", round * 10 + 10));
            assert_eq!(shop.batch(lines(round).as_bytes()), answer);
        }
        // Each key thirty times in one batch.
        let all: String = (40..70).map(lines).collect();
        assert_eq!(shop.batch(all.as_bytes()), ok("ok 700\n"));
    });
    assert!(biggest < 8_000_000, "batch: {biggest}");
    assert!(shop.say("scan") == ok(&list(69)));

    let biggest = biggest_while(&shop, || {
        let all: String = (70..130).map(lines).collect();
        assert_eq!(shop.load(all.as_bytes()), (0, oks(701..=1300).into()));
    });
    assert!(biggest < 8_000_000, "load: {biggest}");
    assert!(shop.say("scan") == ok(&list(129)));

    // When nearly nothing is left, the next change makes it nearly nothing.
    for k in 0..10 {
        shop.say(&format!("del key{k}"));
    }
    assert!(folder_size(&shop) < 1_100_000);
    assert_eq!(shop.say("put a 1"), ok("ok 1311\n"));
    assert_eq!(shop.say("scan"), ok("a\t1\n"));
}

#[test]
fn small_values_and_ended_keys_make_no_big_folder_either() {
    let shop = shop();
    let lines: String = (0..600_000)
        .map(|i| format!("put key{} {i}\n", i % 100))
        .collect();
    let biggest = biggest_while(&shop, || {
        assert_eq!(shop.load(lines.as_bytes()).0, 0);
        assert_eq!(shop.batch(lines.as_bytes()), ok("ok 1200000\n"));
    });
    assert!(biggest < 2_000_000, "{biggest}");

    let value = "x".repeat(900_000);
    let lines: String = (0..5)
        .map(|i| format!("put key{i} {value} ttl 1\n"))
        .collect();
    assert_eq!(shop.batch(lines.as_bytes()), ok("ok 1200005\n"));
    wait_for_change(&0, || shop.say("get key4").0);
    // Reading changes nothing in the files.
    assert_eq!(shop.say("scan").1.lines().count(), 95);
    assert!(folder_size(&shop) > 4_500_000);
    assert_eq!(shop.say("put key0 1"), ok("ok 1200006\n"));
    assert!(folder_size(&shop) < 100_000);
    assert_eq!(shop.say("scan").1.lines().count(), 96);
}

/// Only a store with much that doesn't count is written anew.
#[test]
fn a_big_store_is_left_alone() {
    let shop = shop();
    let value = "x".repeat(1000);
    let lines: String = (0..3000).map(|i| format!("put key{i} {value}\n")).collect();
    let inode = || std::os::unix::fs::MetadataExt::ino(&fs::metadata(shop.data()).unwrap());
    assert_eq!(shop.load(lines.as_bytes()).0, 0);
    let first = inode();
    for _ in 0..3 {
        assert_eq!(shop.load(lines.as_bytes()).0, 0);
        assert_eq!(inode(), first);
    }
    assert_eq!(shop.load(lines.as_bytes()).0, 0);
    assert_ne!(inode(), first);
}

/// If the store can't be made small, the change is made all the same, and nobody hears of it.
#[test]
fn trouble_with_making_it_small_is_no_trouble() {
    let shop = shop();
    let line = |i: usize| format!("put a {i}-{}\n", "x".repeat(500_000));
    let last = |i: usize| ok(&line(i).replace("put a ", ""));
    shop.batch(line(1).as_bytes());
    // Something in the way of the new file, which nobody can remove.
    let in_the_way = shop.dir.join("minikv.data.new");
    fs::create_dir(&in_the_way).unwrap();
    fs::write(in_the_way.join("mine"), "mine").unwrap();
    for i in 2..12 {
        assert_eq!(shop.batch(line(i).as_bytes()), ok(&format!("ok {i}\n")));
    }
    let lines: String = (12..30).map(line).collect();
    assert_eq!(shop.load(lines.as_bytes()), (0, oks(12..=29).into()));
    assert!(shop.say("get a") == last(29));
    assert!(folder_size(&shop) > 5_000_000);
    assert_eq!(shop.say("compact"), (3, "".into()));
    assert_eq!(fs::read(in_the_way.join("mine")).unwrap(), b"mine");
    fs::remove_file(in_the_way.join("mine")).unwrap();
    fs::remove_dir(&in_the_way).unwrap();
    assert_eq!(shop.batch(line(30).as_bytes()), ok("ok 30\n"));
    assert!(folder_size(&shop) < 600_000);
    assert!(shop.say("get a") == last(30));
}

/// A change by somebody else may replace the file only if the owner keeps their access to it.
#[test]
fn nobody_loses_the_access_to_the_file() {
    use minikv::folder::{Folder, RealFolder};
    let temp = tempfile::tempdir().unwrap();
    let folder = RealFolder::open(temp.path().as_os_str()).unwrap().unwrap();
    let file = |name: &str, mode| {
        let path = temp.path().join(name);
        let file = fs::File::create(&path).unwrap();
        file.set_permissions(fs::Permissions::from_mode(mode))
            .unwrap();
        (path, file)
    };
    let (_, new) = file("new", 0o600);
    let (path, old) = file("old", 0o600);
    assert!(folder.same_access(&old, &new).unwrap());
    if std::os::unix::fs::chown(&path, Some(12345), None).is_err() {
        eprintln!("only root can test the rest");
        return;
    }
    for (mode, same) in [(0o600, false), (0o640, false), (0o660, true), (0o666, true)] {
        old.set_permissions(fs::Permissions::from_mode(mode))
            .unwrap();
        assert_eq!(folder.same_access(&old, &new).unwrap(), same, "{mode:o}");
    }
    std::os::unix::fs::chown(&path, Some(12345), Some(12345)).unwrap();
    assert!(!folder.same_access(&old, &new).unwrap());
}
