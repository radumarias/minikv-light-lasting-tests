//! `repair` on a simulated disk: any damage, any stop, and what must never get lost.

use minikv::error::Error;
use minikv::format::{LOG_START, PAGE};
use minikv::repair::repair;
use minikv::store::{Batch, Writer, DATA, NEW_DATA, NOTE, REPAIRED};
use minikv_testkit::repair::{nothing_is_lost, History};
use minikv_testkit::{Dice, Model, Seen, Sim, To, Trouble};
use proptest::prelude::*;

type Changes = Vec<(Vec<u8>, To)>;

#[derive(Clone, Debug)]
enum Do {
    Write(Changes, bool),
    Compact,
    Clock(i64),
}

fn a_key() -> impl Strategy<Value = Vec<u8>> {
    prop::sample::select(vec!["a", "b", "ab", "c", "\0"]).prop_map(|k| k.into())
}

fn changes() -> impl Strategy<Value = Changes> {
    let value = || prop::collection::vec(any::<u8>(), 0..20);
    let to = prop_oneof![
        3 => value().prop_map(To::Put),
        1 => (value(), 1..5u64).prop_map(|(value, seconds)| To::PutFor(value, seconds)),
        1 => Just(To::Del),
    ];
    prop::collection::vec((a_key(), to), 1..6)
}

fn acts() -> impl Strategy<Value = Vec<Do>> {
    let act = prop_oneof![
        8 => (changes(), any::<bool>()).prop_map(|(changes, lines)| Do::Write(changes, lines)),
        1 => Just(Do::Compact),
        1 => (-3000..3000i64).prop_map(Do::Clock),
    ];
    prop::collection::vec(act, 0..8)
}

fn carry_out(history: &mut History, acts: &[Do]) {
    for act in acts {
        match act {
            Do::Write(changes, as_lines) => history.write(changes, *as_lines),
            Do::Compact => history.compact(),
            Do::Clock(ms) => {
                let now = history.sim.now_at(*ms);
                history.sim.set_clock(now);
            }
        }
    }
}

trait Clock {
    fn now_at(&self, ms: i64) -> u64;
}

impl Clock for Sim {
    fn now_at(&self, ms: i64) -> u64 {
        minikv::folder::Folder::now(self).saturating_add_signed(ms)
    }
}

#[derive(Clone, Debug)]
enum Harm {
    Flip(prop::sample::Index, u8, usize),
    /// In one of the pages in front of the log.
    Head(usize, u8),
    Zeros(prop::sample::Index, usize),
    Cut(prop::sample::Index),
    More(Vec<u8>),
}

fn harm() -> impl Strategy<Value = Harm> {
    prop_oneof![
        4 => (any::<prop::sample::Index>(), 1..=255u8, 1..40usize).prop_map(|(i, x, n)| Harm::Flip(i, x, n)),
        2 => (0..3 * PAGE as usize, 1..=255u8).prop_map(|(at, x)| {
            // Mostly where something stands.
            Harm::Head(if x % 4 > 0 { at / 4096 * 4096 + at % 40 } else { at }, x)
        }),
        1 => (any::<prop::sample::Index>(), 1..5000usize).prop_map(|(i, n)| Harm::Zeros(i, n)),
        1 => any::<prop::sample::Index>().prop_map(Harm::Cut),
        1 => prop::collection::vec(any::<u8>(), 1..30).prop_map(Harm::More),
    ]
}

fn apply(harms: &[Harm], bytes: &mut Vec<u8>) {
    let start = LOG_START as usize;
    for harm in harms {
        let len = bytes.len();
        let in_log = |i: &prop::sample::Index| {
            let at = start.min(len.saturating_sub(1));
            at + i.index((len - at).max(1))
        };
        match harm {
            Harm::Flip(i, x, n) => {
                let at = in_log(i).min(len);
                bytes[at..len.min(at + n)].iter_mut().for_each(|b| *b ^= x);
            }
            Harm::Head(at, x) => {
                if let Some(byte) = bytes.get_mut(*at) {
                    *byte ^= x;
                }
            }
            Harm::Zeros(i, n) => {
                let at = i.index(len.max(1)).min(len);
                bytes[at..len.min(at + n)].fill(0);
            }
            Harm::Cut(i) => bytes.truncate(in_log(i)),
            Harm::More(more) => bytes.extend(more),
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1500))]

    /// Twice, with changes in between: the first repair must not make the second one worse.
    #[test]
    fn everything_before_the_damage_comes_back(
        rounds in prop::collection::vec((acts(), prop::collection::vec(harm(), 1..3)), 1..4),
        no_links: bool,
        small_file in prop::sample::select(vec![LOG_START + 200, 1_000_000]),
    ) {
        let mut history = History::default();
        history.sim.set_small_file(small_file);
        if no_links {
            history.sim.set_no_links();
        }
        let mut damaged = Vec::new();
        for (acts, harms) in rounds {
            carry_out(&mut history, &acts);
            let mut bytes = history.data();
            apply(&harms, &mut bytes);
            if !history.damage_and_repair(bytes.clone()) {
                break;
            }
            if history.data() != bytes {
                damaged.push(bytes);
            }
            // What the repairs before this one put away is there too.
            let files = history.sim.all();
            for bytes in &damaged {
                prop_assert!(files.iter().any(|(name, b)| name.contains(".damaged-") && b == bytes));
            }
        }
    }

    #[test]
    fn a_stopped_repair(
        acts in acts(),
        harms in prop::collection::vec(harm(), 1..3),
        left_new in prop::option::of(prop::collection::vec(any::<u8>(), 0..50)),
        no_links: bool,
        (after, what, part, power) in trouble(),
        seed: u64,
    ) {
        let mut history = History::default();
        if no_links {
            history.sim.set_no_links();
        }
        carry_out(&mut history, &acts);
        let good = history.data();
        let mut bad = good.clone();
        apply(&harms, &mut bad);
        history.sim.put(DATA, bad.clone());
        if !matches!(Writer::open(&history.sim).map(|_| ()), Err(Error::Damaged(_))) {
            return Ok(());
        }
        if let Some(bytes) = left_new {
            history.sim.put(NEW_DATA, bytes);
        }
        let expected = history.expected(&good, &bad).map(|moment| moment.model.clone());
        stop_and_go_on(&history.sim, expected.as_ref(), (after, what, part, power), seed);
    }
}

fn trouble() -> impl Strategy<Value = (usize, Trouble, usize, bool)> {
    let what = prop::sample::select(vec![Trouble::Stop, Trouble::Fail, Trouble::Full]);
    (0..30usize, what, any::<usize>(), any::<bool>())
}

/// `repair` on a damaged store, with trouble in the middle. Then the store is damaged as before or as it was
/// at the right moment, all files are there, and what others write next is safe.
fn stop_and_go_on(
    sim: &Sim,
    expected: Option<&Model>,
    (after, what, part, power): (usize, Trouble, usize, bool),
    seed: u64,
) {
    let mut dice = Dice::new(seed);
    let before = sim.all();
    sim.trouble(after, what, part);
    let done = repair(sim);
    let hit = sim.had_trouble();
    if done.is_err() && what != Trouble::Stop && sim.read(DATA) == before.get(DATA).cloned() {
        assert_eq!(sim.all(), before, "it failed, so all has to be as before");
    }
    if hit && what == Trouble::Full && expected.is_some() {
        let is_done = sim.read(DATA) != before.get(DATA).cloned();
        assert_eq!(done.is_ok(), is_done, "a full disk leaves no doubt");
    }
    if power {
        sim.power_cut(&mut dice);
    } else {
        sim.restart();
    }
    nothing_is_lost(sim, &before);
    let Some(expected) = expected else {
        assert!(matches!(done, Err(Error::Refused(_))));
        return;
    };
    match Seen::read(sim) {
        Err(Error::Damaged(_)) => {
            assert!(done.is_err(), "it said ok");
            assert_eq!(sim.read(DATA), before.get(DATA).cloned());
        }
        Err(e) => panic!("{e}"),
        Ok(seen) => assert_eq!(seen, expected.seen(sim)),
    }
    nothing_is_lost(sim, &before);
    // Somebody else goes on, or `repair` is called again. Then what was said has to be safe.
    let mut model = expected.clone();
    let mut damaged = false;
    if dice.below(2) == 0 {
        let mut batch = Batch::default();
        batch.put(b"next", b"1", None);
        match Writer::open(sim).and_then(|mut w| w.write(&batch)) {
            Ok(()) => model.put(b"next", b"1", None),
            Err(Error::Damaged(_)) => damaged = true,
            Err(e) => panic!("{e}"),
        }
    } else {
        assert_eq!(repair(sim).unwrap().writes, expected.writes);
    }
    sim.power_cut(&mut dice);
    if damaged {
        assert_eq!(repair(sim).unwrap().writes, expected.writes);
    }
    assert_eq!(Seen::read(sim).unwrap(), model.seen(sim));
    nothing_is_lost(sim, &before);
}

fn put(key: &str, value: &str) -> (Vec<u8>, To) {
    (key.into(), To::Put(value.into()))
}

/// Ten writes, each alone or all in one `load`.
fn ten(as_lines: bool) -> History {
    let mut history = History::default();
    let all: Changes = (1..=10)
        // `a` is written again and again, so its older values are needed.
        .map(|i| put(["a", "b"][i % 2], &format!("value {i}")))
        .collect();
    if as_lines {
        history.write(&all, true);
    } else {
        all.chunks(1).for_each(|one| history.write(one, false));
    }
    history
}

#[test]
fn every_single_wrong_byte() {
    for as_lines in [false, true] {
        let good = ten(as_lines).data();
        for at in 0..good.len() {
            if at % 4096 > 64 && at < LOG_START as usize && at % 97 != 0 {
                continue;
            }
            for flip in [1, 0x80] {
                let mut history = ten(as_lines);
                let mut bytes = good.clone();
                bytes[at] ^= flip;
                assert!(history.damage_and_repair(bytes), "byte {at}");
                // Damage in front of the writes takes none of them away.
                if at < LOG_START as usize + 25 {
                    assert_eq!(history.model().writes, 10, "byte {at}");
                }
                let seventh = good.windows(7).position(|w| w == b"value 7").unwrap();
                if (seventh..seventh + 7).contains(&at) {
                    assert_eq!(history.model().writes, 6);
                }
                history.write(&[put("c", "new")], false);
            }
        }
    }
}

#[test]
fn every_length_of_a_cut_file() {
    for as_lines in [false, true] {
        let good = ten(as_lines).data();
        for len in (0..good.len()).filter(|len| len % 4096 < 64 || *len > LOG_START as usize) {
            ten(as_lines).damage_and_repair(good[..len].to_vec());
        }
    }
}

#[test]
fn every_moment_to_stop() {
    let start = || {
        let mut history = History::default();
        history.write(&[put("a", "1")], false);
        history.write(&[put("a", "2"), put("b", "2"), put("a", "3")], true);
        history
    };
    let good = start().data();
    let mut bad = good.clone();
    let at = good.len() - 30;
    bad[at] ^= 1;
    let expected = start().expected(&good, &bad).unwrap().model.clone();
    assert_eq!(expected.writes, 3);
    for no_links in [false, true] {
        for left_new in [false, true] {
            let sim = |history: History| {
                history.sim.put(DATA, bad.clone());
                if left_new {
                    history.sim.put(NEW_DATA, b"half".to_vec());
                }
                if no_links {
                    history.sim.set_no_links();
                }
                history.sim
            };
            let whole = sim(start());
            let steps = whole.steps();
            repair(&whole).unwrap();
            let steps = whole.steps() - steps;
            assert!(steps > 12);
            for after in 0..steps {
                for what in [Trouble::Stop, Trouble::Fail, Trouble::Full] {
                    for round in 0..24 {
                        let trouble = (after, what, round / 2, round % 2 == 0);
                        stop_and_go_on(&sim(start()), Some(&expected), trouble, round as u64);
                    }
                }
            }
        }
    }
}

/// A batch is there whole or not at all, also in a file from before there was a mark for lines of `load`.
#[test]
fn no_half_batch() {
    let mut history = ten(false);
    history.write(
        &[put("x", "one"), put("y", "two"), put("x", "three")],
        false,
    );
    let mut bytes = history.data();
    let at = bytes.windows(5).position(|w| w == b"three").unwrap();
    bytes[at] ^= 1;
    assert!(history.damage_and_repair(bytes));
    assert_eq!(history.model().writes, 10);
}

/// `compact` was stopped just before the end, so the new file is whole. Then the old one gets damaged.
#[test]
fn a_whole_new_file_is_used() {
    let sim_with = |steps_left: usize| {
        let history = ten(false);
        let sim = history.sim.clone();
        let mut writer = Writer::open(&sim).unwrap();
        sim.trouble(steps_left, Trouble::Stop, 0);
        assert!(writer.compact().is_err());
        sim.restart();
        (history, sim)
    };
    let mut whole = 0;
    // Making the file, its log, its head, its sync, its new name.
    for steps_left in 0..5 {
        let (history, sim) = sim_with(steps_left);
        let left = sim.read(NEW_DATA);
        let mut bytes = history.data();
        let at = bytes.windows(7).position(|w| w == b"value 7").unwrap();
        bytes[at] ^= 1;
        sim.put(DATA, bytes.clone());
        let done = repair(&sim).unwrap();
        assert!([6, 10].contains(&done.writes));
        if done.writes == 10 {
            whole += 1;
            assert_eq!(Seen::read(&sim).unwrap(), history.model().seen(&sim));
        } else if let Some(left) = left {
            assert_eq!(sim.read("minikv.data.new.damaged-1"), Some(left));
        }
        assert_eq!(sim.read("minikv.data.damaged-1"), Some(bytes));
    }
    assert!(whole > 0);

    // It is not sure that such a file has everything: then only what the damaged one says counts.
    let (history, sim) = sim_with(4);
    let mut bytes = history.data();
    let at = bytes.windows(7).position(|w| w == b"value 7").unwrap();
    bytes[at] ^= 1;
    let mut older = ten(false);
    older.write(&[put("z", "11")], false);
    let mut newer = older.data();
    newer[at] ^= 1;
    for (bytes, name) in [
        (newer, "a newer write"),
        (
            {
                bytes[4096] ^= 1;
                bytes
            },
            "a slot",
        ),
    ] {
        let (_, sim) = sim_with(4);
        let left = sim.read(NEW_DATA);
        sim.put(DATA, bytes);
        assert_eq!(repair(&sim).unwrap().writes, 6, "{name}");
        assert_eq!(sim.read("minikv.data.new.damaged-1"), left);
    }
    drop(sim);
}

/// From the review: the first sector of the log holds the empty first group and the first writes. The slots
/// know that there never was a `compact`, if each write was a group of its own.
#[test]
fn the_first_sector_is_gone() {
    let mut history = ten(false);
    let mut bytes = history.data();
    bytes[LOG_START as usize..].fill(0);
    assert!(history.damage_and_repair(bytes));
    assert_eq!(history.model(), Model::default());
    history.write(&[put("a", "new")], false);

    // Here something may have been in it.
    let mut compacted = ten(false);
    compacted.compact();
    compacted.write(&[put("a", "new")], false);
    let mut lines = ten(true);
    lines.write(&[put("a", "1"), put("b", "2")], true);
    lines.write(&[put("a", "3"), put("b", "4")], true);
    for mut history in [compacted, lines] {
        let mut bytes = history.data();
        bytes[LOG_START as usize..].fill(0);
        assert!(!history.damage_and_repair(bytes));
    }
}

/// `repair` was stopped right after the damaged file got replaced. A `load` that was waiting goes on, says
/// `ok`, and then the power fails.
#[test]
fn a_waiting_writer_after_a_stopped_repair() {
    let mut put_away = 0;
    for after in 0..25 {
        for seed in 0..20 {
            let history = ten(false);
            let sim = &history.sim;
            let mut waiting = Writer::open(sim).unwrap();
            let mut bytes = history.data();
            let at = bytes.windows(7).position(|w| w == b"value 7").unwrap();
            bytes[at] ^= 1;
            sim.put(DATA, bytes);
            sim.trouble(after, Trouble::Stop, 0);
            let _ = repair(sim);
            sim.restart();
            if waiting.refresh().is_err() {
                continue;
            }
            put_away += 1;
            let mut batch = Batch::default();
            batch.put(b"c", b"7", None);
            waiting.write(&batch).unwrap();
            sim.power_cut(&mut Dice::new(seed));
            assert_eq!(Seen::read(sim).unwrap().writes, 7, "stopped after {after}");
        }
    }
    assert!(put_away > 0);
}

#[test]
fn a_disk_that_fails_changes_nothing() {
    let mut history = ten(false);
    // More than what is read in one go.
    history.write(&[put("long", &"x".repeat(900_000))], false);
    let good = history.data();
    let mut bad = good.clone();
    let at = good.windows(7).position(|w| w == b"value 7").unwrap();
    bad[at] ^= 1;
    // Also behind the damage, and also if nothing else is wrong.
    let last = good.len() - 10;
    for bytes in [good, bad] {
        for place in [5, 5000, at - 100, at + 100, last] {
            history.sim.put(DATA, bytes.clone());
            history.sim.set_bad_place(Some(place));
            let before = history.sim.all();
            assert!(matches!(repair(&history.sim), Err(Error::Io(..))));
            assert_eq!(history.sim.all(), before);
        }
    }
}

#[test]
fn where_nothing_can_be_brought_back() {
    let sim = Sim::default();
    assert!(matches!(repair(&sim), Err(Error::Refused(_))));
    assert!(sim.all().is_empty());

    let history = ten(false);
    history.sim.delete(DATA);
    let before = history.sim.all();
    assert!(before.contains_key(NOTE) && !before.contains_key(REPAIRED));
    assert!(matches!(repair(&history.sim), Err(Error::Lost(_))));
    assert_eq!(history.sim.all(), before);

    let mut history = ten(true);
    history.compact();
    history.write(&[put("a", "11")], false);
    let mut bytes = history.data();
    bytes[LOG_START as usize + 30] ^= 1;
    assert!(!history.damage_and_repair(bytes));
}

/// A `load` that waits for its next line goes on with the repaired store.
#[test]
fn a_waiting_writer_goes_on() {
    let history = ten(false);
    let sim = &history.sim;
    let mut waiting = Writer::open(sim).unwrap();
    let mut bytes = history.data();
    let at = bytes.windows(7).position(|w| w == b"value 7").unwrap();
    bytes[at] ^= 1;
    sim.put(DATA, bytes);
    assert_eq!(repair(sim).unwrap().writes, 6);
    waiting.refresh().unwrap();
    let mut batch = Batch::default();
    batch.put(b"c", b"7", None);
    waiting.write(&batch).unwrap();
    assert_eq!(waiting.writes(), 7);
    sim.power_cut(&mut Dice::new(1));
    assert_eq!(Seen::read(sim).unwrap().writes, 7);
}
