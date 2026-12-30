//! The store on a simulated disk: stops, power cuts, failures and damage, at random moments.

use minikv::error::Error;
use minikv::folder::Folder;
use minikv::format::{State, LOG_START, PAGE, STATE_LEN};
use minikv::store::{self, Writer, DATA, NEW_DATA, NOTE};
use minikv_testkit::{batch_of, run, Act, Dice, Model, Seen, Sim, To, Trouble};
use proptest::prelude::*;

type Changes = Vec<(Vec<u8>, To)>;

fn a_key() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        8 => prop::sample::select(vec!["a", "b", "ab", "c", "\0", "\u{ff}"]).prop_map(|k| k.into()),
        1 => prop::collection::vec(any::<u8>(), 1..=1024),
    ]
}

fn a_value() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        6 => prop::collection::vec(any::<u8>(), 0..20),
        1 => (any::<u8>(), 0..3000usize).prop_map(|(b, n)| vec![b; n]),
    ]
}

fn changes() -> impl Strategy<Value = Changes> {
    prop::collection::vec(
        (
            a_key(),
            prop_oneof![
                2 => a_value().prop_map(To::Put),
                2 => (a_value(), prop_oneof![3 => 1..5u64, 1 => 1..=1_000_000_000u64])
                    .prop_map(|(value, seconds)| To::PutFor(value, seconds)),
                1 => Just(To::Del),
            ],
        ),
        0..5,
    )
}

fn act() -> impl Strategy<Value = Act> {
    let what = prop_oneof![
        4 => Just(Trouble::Stop),
        2 => Just(Trouble::Fail),
        1 => Just(Trouble::Full),
    ];
    prop_oneof![
        4 => changes().prop_map(Act::Write),
        4 => changes().prop_map(Act::Lines),
        3 => (a_key(), prop::option::weighted(0.2, a_value()), a_value())
            .prop_map(|(key, old, new)| Act::If { key, old, new }),
        2 => Just(Act::Compact),
        1 => Just(Act::Reopen),
        2 => Just(Act::Swap),
        3 => prop_oneof![
            (-5..6i64).prop_map(|s| s * 1000),
            -5000..5000i64,
            any::<i32>().prop_map(|ms| ms.into()),
        ]
        .prop_map(Act::Clock),
        4 => (0..14usize, what, any::<usize>(), any::<bool>())
            .prop_map(|(after, what, part, power)| Act::Trouble { after, what, part, power }),
    ]
}

fn everything_says_damaged(sim: &Sim) -> bool {
    let files = sim.all();
    let mut batch = store::Batch::default();
    batch.put(b"new", b"value", None);
    let answers = [
        store::get(sim, b"a").map(|_| ()),
        store::get(sim, b"no such key").map(|_| ()),
        store::list(sim).map(|_| ()),
        store::swap(sim, b"a", b"no such value", b"1").map(|_| ()),
        Writer::open(sim).and_then(|mut w| w.write(&batch)),
        Writer::open(sim).and_then(|mut w| w.compact()),
    ];
    let damaged = answers
        .iter()
        .filter(|a| matches!(a, Err(Error::Damaged(_) | Error::Lost(_))))
        .count();
    if damaged == answers.len() {
        assert_eq!(sim.all(), files, "a damaged store was changed");
        return true;
    }
    assert_eq!(damaged, 0, "only some commands noticed: {answers:?}");
    for (name, bytes) in files {
        sim.put(&name, bytes);
    }
    false
}

/// With the first two, nearly every change makes the store small by itself.
fn small_file() -> impl Strategy<Value = u64> {
    prop::sample::select(vec![LOG_START + 25, LOG_START + 200, 1_000_000])
}

/// A store in peace, made in some way.
fn a_store() -> impl Strategy<Value = (Sim, Model)> {
    (
        prop::collection::vec(act(), 1..12),
        changes(),
        any::<u64>(),
        small_file(),
    )
        .prop_map(|(mut acts, mut last, seed, small_file)| {
            // At the end one more change without trouble, so that nothing is left cut off. It has to
            // change something: see `what_was_cut_off_can_change`.
            last.push((b"a".to_vec(), To::Del));
            acts.push(Act::Reopen);
            let sim = Sim::default();
            sim.set_small_file(small_file);
            let mut model = run(&sim, &acts, seed);
            sim.set_small_file(1_000_000);
            let batch = batch_of(&sim, &last, &mut model);
            Writer::open(&sim).unwrap().write(&batch).unwrap();
            (sim, model)
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1500))]

    #[test]
    fn what_was_promised_survives_any_stop(
        acts in prop::collection::vec(act(), 1..25),
        seed: u64,
        small_file in small_file(),
    ) {
        let sim = Sim::default();
        sim.set_small_file(small_file);
        run(&sim, &acts, seed);
    }

    /// The copy is written into a folder of its own, so only that one can be half done.
    #[test]
    fn a_copy_is_whole_or_no_store(
        (sim, mut model) in a_store(),
        later: i32,
        trouble in prop::option::of((0..14usize, any::<usize>(), any::<bool>(), 0..3usize)),
        more in changes(),
        seed: u64,
    ) {
        sim.set_clock(sim.now().saturating_add_signed(later.into()));
        let list = store::list(&sim).unwrap().unwrap();
        let mut copied = model.clone();
        copied.compact(sim.now());
        // Others go on while the copy is written.
        let mut writer = Writer::open(&sim).unwrap();
        writer.write(&batch_of(&sim, &more, &mut model)).unwrap();
        writer.compact().unwrap();
        model.compact(sim.now());

        let copy = Sim::default();
        copy.set_clock(sim.now());
        let (mut power, mut hit) = (false, false);
        if let Some((after, part, power_fails, what)) = trouble {
            copy.trouble(after, [Trouble::Stop, Trouble::Fail, Trouble::Full][what], part);
            power = power_fails;
        }
        let done = list.write_copy(&copy);
        hit |= copy.had_trouble();
        if power || done.is_ok() {
            copy.power_cut(&mut Dice::new(seed));
        } else {
            copy.restart();
        }
        if done.is_err() {
            prop_assert!(hit);
            // Nothing at all is only possible under the name that no user gave.
            if copy.all().is_empty() || everything_says_damaged(&copy) {
                return Ok(());
            }
        }
        prop_assert_eq!(Seen::read(&copy).unwrap(), copied.seen(&copy));
        copied.check_all_ends(&copy);
        let mut next = store::Batch::default();
        next.del(b"no such key");
        let mut writer = Writer::open(&copy).unwrap();
        writer.write(&next).unwrap();
        prop_assert_eq!(writer.writes(), copied.writes + 1);
        prop_assert_eq!(Seen::read(&sim).unwrap(), model.seen(&sim));
    }

    #[test]
    fn wrong_bytes_are_noticed(
        (sim, model) in a_store(),
        at: prop::sample::Index,
        in_head: bool,
        flip in 1..=255u8,
        len in prop_oneof![Just(1usize), 1..600usize],
    ) {
        let mut bytes = sim.read(DATA).unwrap();
        let at = at.index(if in_head { 3 * PAGE as usize } else { bytes.len() });
        let to = bytes.len().min(at + len);
        for byte in &mut bytes[at..to] {
            *byte ^= flip;
        }
        sim.put(DATA, bytes);
        // The last bytes of a slot changed in just the right way look like a write that was cut off
        // there. Then nothing may be missing.
        let in_slot = at % PAGE as usize <= STATE_LEN && (1..3).contains(&(at / PAGE as usize));
        let fine = everything_says_damaged(&sim) || (in_slot && Seen::read(&sim).unwrap() == model.seen(&sim));
        prop_assert!(fine);
    }

    #[test]
    fn a_file_that_is_too_short_is_noticed((sim, _) in a_store(), at: prop::sample::Index) {
        let mut bytes = sim.read(DATA).unwrap();
        bytes.truncate(at.index(bytes.len()));
        sim.put(DATA, bytes);
        prop_assert!(everything_says_damaged(&sim));
    }

    #[test]
    fn a_piece_of_the_file_in_the_wrong_place_is_noticed(
        (sim, model) in a_store(),
        from: prop::sample::Index,
        to: prop::sample::Index,
        len in 1..700usize,
    ) {
        let old = sim.read(DATA).unwrap();
        let mut bytes = old.clone();
        let (from, to) = (from.index(old.len()), to.index(old.len()));
        let len = len.min(old.len() - from.max(to));
        bytes.copy_within(from..from + len, to);
        let same = bytes == old;
        sim.put(DATA, bytes);
        prop_assert!(everything_says_damaged(&sim) || Seen::read(&sim).unwrap() == model.seen(&sim));
        if same {
            prop_assert_eq!(Seen::read(&sim).unwrap(), model.seen(&sim));
        }
    }

    #[test]
    fn an_older_file_with_a_newer_part_is_noticed((sim, _) in a_store(), mut more in changes(), page in 1..3usize) {
        more.push((b"a".to_vec(), To::Del));
        // The disk lost one of the last writes, though it said that it was safe.
        let old = sim.read(DATA).unwrap();
        let mut writer = Writer::open(&sim).unwrap();
        writer.write(&batch_of(&sim, &more, &mut Model::default())).unwrap();
        writer.write(&batch_of(&sim, &more, &mut Model::default())).unwrap();
        let seen = Seen::read(&sim).unwrap();
        let mut bytes = sim.read(DATA).unwrap();
        let range = page * PAGE as usize..((page + 1) * PAGE as usize).min(old.len());
prop_assert!(bytes[range.clone()] != old[range.clone()]);
        bytes[range.clone()].copy_from_slice(&old[range]);
        sim.put(DATA, bytes);
        prop_assert!(everything_says_damaged(&sim) || Seen::read(&sim).unwrap() == seen);
    }
}

fn small_store() -> (Sim, Model) {
    let sim = Sim::default();
    let mut model = Model::default();
    let mut writer = Writer::open(&sim).unwrap();
    for i in 0..5u8 {
        // Two of the five end by themselves, one of them soon.
        let to = match i {
            1 => To::PutFor(vec![i; 9], 1),
            3 => To::PutFor(vec![i; 9], 1_000_000_000),
            _ => To::Put(vec![i; 9]),
        };
        let batch = batch_of(&sim, &[(vec![b'a' + i], to)], &mut model);
        writer.write(&batch).unwrap();
    }
    (sim, model)
}

#[test]
fn every_single_wrong_bit_is_noticed() {
    let (sim, _) = small_store();
    let good = sim.read(DATA).unwrap();
    for at in 0..good.len() {
        // In the long rows of zeros a few are enough.
        if at % 4096 > 64 && at < 3 * 4096 && at % 97 != 0 {
            continue;
        }
        for bit in 0..8 {
            let mut bytes = good.clone();
            bytes[at] ^= 1 << bit;
            sim.put(DATA, bytes);
            assert!(everything_says_damaged(&sim), "byte {at}, bit {bit}");
        }
    }
}

#[test]
fn every_moment_to_stop() {
    let write = |key: &str, value: &str| {
        Act::Write(vec![
            (key.into(), To::Put(value.into())),
            ("x".into(), To::Del),
        ])
    };
    // Counted once without a stop, then stopped at each step and in each part of a slot.
    let acts = [
        write("a", "1"),
        Act::Lines(vec![
            ("b".into(), To::PutFor("2".into(), 1)),
            ("b".into(), To::Del),
            ("b".into(), To::PutFor("3".into(), 1)),
        ]),
        Act::Clock(1000),
        Act::Compact,
        write("a", "3"),
        Act::If {
            key: "a".into(),
            old: Some("3".into()),
            new: "5".into(),
        },
        // Not counted: here, all is well again.
        write("c", "4"),
    ];
    for small_file in [LOG_START + 25, 1_000_000] {
        every_moment_to_stop_in(&acts, small_file);
    }
}

fn every_moment_to_stop_in(acts: &[Act], small_file: u64) {
    let sim = Sim::default();
    sim.set_small_file(small_file);
    run(&sim, &acts[..acts.len() - 1], 0);
    let steps = sim.steps();
    assert!(steps > 15);
    for after in 0..steps {
        for part in 0..=STATE_LEN {
            for what in [Trouble::Stop, Trouble::Fail, Trouble::Full] {
                for power in [false, true] {
                    let mut all = vec![Act::Trouble {
                        after,
                        what,
                        part,
                        power,
                    }];
                    all.extend(acts.to_vec());
                    let sim = Sim::default();
                    sim.set_small_file(small_file);
                    run(&sim, &all, (after * 100 + part) as u64);
                }
            }
        }
    }
}

/// Found by the random test. The last sync of a change fails, so nobody hears `ok`, but the change is
/// seen. The next writer is stopped by a power cut while its own group is half written: the group
/// before it is whole, though its slot isn't safe, and it must not vanish again.
#[test]
fn a_change_that_was_seen_stays_behind_a_failed_sync() {
    let write = |value: &str| Act::Write(vec![("a".into(), To::Put(value.into()))]);
    let trouble = |after, what, part, power| Act::Trouble {
        after,
        what,
        part,
        power,
    };
    for after in 0..7 {
        for part in 0..60 {
            for seed in 0..40 {
                let acts = [
                    write("1"),
                    Act::Reopen,
                    trouble(4, Trouble::Fail, 0, false),
                    write("2"),
                    trouble(after, Trouble::Stop, part, true),
                    write("a longer value than before"),
                ];
                run(&Sim::default(), &acts, seed);
            }
        }
    }
}

/// From the first review: a `load` that waits doesn't know of a group that a killed `put` left whole.
/// `get` shows it, so the next line of `load` must not take it away.
#[test]
fn a_waiting_writer_keeps_what_a_stopped_one_left() {
    let write = |value: &str| Act::Write(vec![(value.into(), To::Put(value.into()))]);
    for after in 0..8 {
        for part in 0..60 {
            let acts = [
                write("1"),
                Act::Swap,
                Act::Trouble {
                    after,
                    what: Trouble::Stop,
                    part,
                    power: false,
                },
                write("3"),
                Act::Swap,
                write("4"),
            ];
            run(&Sim::default(), &acts, part as u64);
        }
    }
}

/// The change that made it a `no` was never answered with `ok`, but now it has to stay.
#[test]
fn a_no_stays_right_when_the_power_fails() {
    let mut no = 0;
    for after in 0..8 {
        for seed in 0..50 {
            let (sim, _) = small_store();
            let mut batch = store::Batch::default();
            batch.put(b"a", b"new", None);
            let mut writer = Writer::open(&sim).unwrap();
            sim.trouble(after, Trouble::Stop, seed);
            let _ = writer.write(&batch);
            sim.restart();
            let done = store::swap(&sim, b"a", &[0; 9], b"mine").unwrap();
            sim.power_cut(&mut Dice::new(seed as u64));
            let expected = if done.is_some() { b"mine" } else { &b"new"[..] };
            assert_eq!(store::get(&sim, b"a").unwrap().unwrap(), expected);
            no += done.is_none() as usize;
        }
    }
    assert!((50..350).contains(&no), "{no}");
}

#[test]
fn what_get_shows_stays_when_the_power_fails() {
    for after in 0..8 {
        for seed in 0..50 {
            let (sim, _) = small_store();
            let batch = batch_of(
                &sim,
                &[(b"a".to_vec(), To::Put(b"new".to_vec()))],
                &mut Model::default(),
            );
            let mut writer = Writer::open(&sim).unwrap();
            sim.trouble(after, Trouble::Stop, seed);
            let _ = writer.write(&batch);
            sim.restart();
            let shown = store::get(&sim, b"a").unwrap();
            sim.power_cut(&mut Dice::new(seed as u64));
            assert_eq!(store::get(&sim, b"a").unwrap(), shown);
        }
    }
}

#[test]
fn a_stopped_compact_is_cleaned_up_by_the_next_change() {
    let (sim, mut model) = small_store();
    for after in 0..5 {
        let mut writer = Writer::open(&sim).unwrap();
        sim.trouble(after, Trouble::Stop, 5);
        let _ = writer.compact();
        sim.restart();
        let batch = batch_of(&sim, &[(b"a".to_vec(), To::Del)], &mut model);
        Writer::open(&sim).unwrap().write(&batch).unwrap();
        assert_eq!(sim.read(NEW_DATA), None, "after {after} steps");
        assert_eq!(Seen::read(&sim).unwrap(), model.seen(&sim));
    }
}

#[test]
fn a_lost_file_is_noticed() {
    let (sim, _) = small_store();
    sim.delete(DATA);
    assert!(everything_says_damaged(&sim));
}

#[test]
fn the_data_file_alone_is_enough() {
    let (sim, model) = small_store();
    let copy = Sim::default();
    copy.put(DATA, sim.read(DATA).unwrap());
    assert_eq!(Seen::read(&copy).unwrap(), model.seen(&copy));
    assert!(copy.exists_note(), "the next writer writes the note again");
}

trait Note {
    fn exists_note(&self) -> bool;
}
impl Note for Sim {
    fn exists_note(&self) -> bool {
        self.read(NOTE).is_some()
    }
}

#[test]
fn what_was_cut_off_goes_without_a_trace() {
    let (sim, model) = small_store();
    let good = sim.read(DATA).unwrap();
    for tail in [
        &b"\x01"[..],
        &[0; 5000],
        &[3; 40],
        b"\x01\x01\0\x05\0\0\0kval",
    ] {
        let mut bytes = good.clone();
        bytes.extend_from_slice(tail);
        sim.put(DATA, bytes);
        assert_eq!(Seen::read(&sim).unwrap(), model.seen(&sim));
        let mut writer = Writer::open(&sim).unwrap();
        let mut after = model.clone();
        writer
            .write(&batch_of(&sim, &[(b"z".to_vec(), To::Del)], &mut after))
            .unwrap();
        assert_eq!(Seen::read(&sim).unwrap(), after.seen(&sim));
    }
}

#[test]
fn a_failed_compact_leaves_nothing_behind() {
    let (sim, model) = small_store();
    let mut writer = Writer::open(&sim).unwrap();
    sim.trouble(1, Trouble::Full, 0);
    assert!(matches!(writer.compact(), Err(Error::Io(..))));
    sim.restart();
    assert_eq!(sim.read(NEW_DATA), None);
    assert_eq!(Seen::read(&sim).unwrap(), model.seen(&sim));
}

#[test]
fn somebody_else_wrote_meanwhile() {
    let (sim, mut model) = small_store();
    let mut one = Writer::open(&sim).unwrap();
    let mut two = Writer::open(&sim).unwrap();
    for i in 0..12u8 {
        let batch = batch_of(&sim, &[(vec![i], To::Put(vec![i]))], &mut model);
        let writer = if i % 3 == 0 { &mut two } else { &mut one };
        writer.refresh().unwrap();
        if i % 5 == 4 {
            writer.compact().unwrap();
        }
        writer.write(&batch).unwrap();
        assert_eq!(Seen::read(&sim).unwrap(), model.seen(&sim));
    }
}

#[test]
fn the_states_of_a_new_store_never_change() {
    // Files that exist must stay readable: this is the format, byte for byte.
    let sim = Sim::default();
    let mut writer = Writer::open(&sim).unwrap();
    writer
        .write(&batch_of(
            &sim,
            &[(b"milk".to_vec(), To::Put(b"2".to_vec()))],
            &mut Model::default(),
        ))
        .unwrap();
    let bytes = sim.read(DATA).unwrap();
    assert_eq!(&bytes[..16], b"minikv store 1\n\0");
    let state = State::from_bytes(&bytes[4096..4136]).unwrap();
    assert_eq!(
        (state.groups, state.writes, state.end),
        (2, 1, bytes.len() as u64)
    );
    let log: String = bytes[3 * 4096..]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(log, "0301000000000000000000000000000000ee41b1bef7d8abae010400010000006d696c6b32707fd1a0fc42b29d0302000000000000000100000000000000d13205286a3abae9");
}

/// A key with an end, stored by a store whose clock says 1,000,000 ms.
#[test]
fn the_bytes_of_a_key_with_an_end_never_change() {
    let sim = Sim::default();
    let change = (b"k".to_vec(), To::PutFor(b"v".to_vec(), 2));
    let mut writer = Writer::open(&sim).unwrap();
    let batch = batch_of(&sim, &[change], &mut Model::default());
    writer.write(&batch).unwrap();
    let bytes = sim.read(DATA).unwrap();
    let entry = &bytes[3 * 4096 + 25..][..17];
    let until = 1_002_000u64.to_le_bytes();
    assert_eq!(entry, [&[4, 1, 0, 1, 0, 0, 0][..], &until, b"kv"].concat());
}

/// The clock is asked when the change is written, not when the store is opened: a `load` can wait for
/// its next line as long as it wants.
#[test]
fn the_seconds_count_from_the_write() {
    let sim = Sim::default();
    let mut writer = Writer::open(&sim).unwrap();
    sim.set_clock(5_000_000);
    let mut model = Model::default();
    let changes = [(b"a".to_vec(), To::PutFor(b"1".to_vec(), 60))];
    let batch = batch_of(&sim, &changes, &mut model);
    writer.write(&batch).unwrap();
    model.check_all_ends(&sim);
    sim.set_clock(5_059_999);
    assert_eq!(store::get(&sim, b"a").unwrap(), Some(b"1".to_vec()));
    sim.set_clock(5_060_000);
    assert_eq!(store::get(&sim, b"a").unwrap(), None);
}

/// What the user asked for: a wrong clock may end a key too early or too late, but an older value
/// never comes back, and keys without an end are never touched.
#[test]
fn an_older_value_never_comes_back() {
    let sim = Sim::default();
    let mut writer = Writer::open(&sim).unwrap();
    let old = [
        (b"login".to_vec(), To::Put(b"old".to_vec())),
        (b"stays".to_vec(), To::Put(b"1".to_vec())),
    ];
    let mut model = Model::default();
    writer.write(&batch_of(&sim, &old, &mut model)).unwrap();
    let new = [(b"login".to_vec(), To::PutFor(b"new".to_vec(), 10))];
    writer.write(&batch_of(&sim, &new, &mut model)).unwrap();
    for compact in [false, true] {
        for clock in [u64::MAX, 0, 1_005_000, 1_010_000, 2_000_000] {
            sim.set_clock(clock);
            let login = store::get(&sim, b"login").unwrap();
            assert_ne!(login, Some(b"old".to_vec()));
            assert_eq!(login.is_some(), !compact && clock < 1_010_000, "{clock}");
            assert_eq!(store::get(&sim, b"stays").unwrap(), Some(b"1".to_vec()));
        }
        writer.compact().unwrap();
    }
}

/// From the review of request 3: a batch without lines leaves what was cut off behind the end of the
/// log. Whatever happens to those bytes is no damage, and the next change goes over them.
#[test]
fn what_was_cut_off_can_change() {
    let (sim, mut model) = small_store();
    let end = sim.read(DATA).unwrap().len();
    let mut writer = Writer::open(&sim).unwrap();
    // The first step writes the slot once more, the second one the group.
    sim.trouble(1, Trouble::Stop, 50);
    let lost = [(b"lost".to_vec(), To::Put(vec![1; 100]))];
    let batch = batch_of(&sim, &lost, &mut Model::default());
    assert!(writer.write(&batch).is_err());
    sim.restart();
    let mut writer = Writer::open(&sim).unwrap();
    writer.write(&store::Batch::default()).unwrap();
    assert_eq!(writer.writes(), model.writes);
    let bytes = sim.read(DATA).unwrap();
    assert_eq!(bytes.len(), end + 50);
    for at in end..bytes.len() {
        let mut other = bytes.clone();
        other[at] ^= 1;
        for other in [other, bytes[..at].to_vec()] {
            sim.put(DATA, other);
            assert_eq!(Seen::read(&sim).unwrap(), model.seen(&sim));
        }
    }
    let batch = batch_of(&sim, &lost, &mut model);
    Writer::open(&sim).unwrap().write(&batch).unwrap();
    assert_eq!(Seen::read(&sim).unwrap(), model.seen(&sim));
}
