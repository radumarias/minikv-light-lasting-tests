//! The store on a simulated disk: stops, power cuts, failures and damage, at random moments.

use minikv::error::Error;
use minikv::format::{State, PAGE, STATE_LEN};
use minikv::store::{self, Writer, DATA, NEW_DATA, NOTE};
use minikv_testkit::{batch_of, run, Act, Dice, Model, Sim, Trouble};
use proptest::prelude::*;

type Changes = Vec<(Vec<u8>, Option<Vec<u8>>)>;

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
            prop_oneof![3 => a_value().prop_map(Some), 1 => Just(None)],
        ),
        1..5,
    )
}

fn act() -> impl Strategy<Value = Act> {
    let what = prop_oneof![
        4 => Just(Trouble::Stop),
        2 => Just(Trouble::Fail),
        1 => Just(Trouble::Full),
    ];
    prop_oneof![
        6 => changes().prop_map(Act::Write),
        2 => Just(Act::Compact),
        1 => Just(Act::Reopen),
        2 => Just(Act::Swap),
        4 => (0..14usize, what, any::<usize>(), any::<bool>())
            .prop_map(|(after, what, part, power)| Act::Trouble { after, what, part, power }),
    ]
}

fn everything_says_damaged(sim: &Sim) -> bool {
    let files = sim.all();
    let mut batch = store::Batch::default();
    batch.put(b"new", b"value");
    let answers = [
        store::get(sim, b"a").map(|_| ()),
        store::get(sim, b"no such key").map(|_| ()),
        store::list(sim).map(|_| ()),
        Writer::open(sim).and_then(|mut w| w.write(&batch)),
        Writer::open(sim).and_then(|mut w| w.compact()),
    ];
    let damaged = answers
        .iter()
        .filter(|a| matches!(a, Err(Error::Damaged(_))))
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

/// A store in peace, made in some way.
fn a_store() -> impl Strategy<Value = (Sim, Model)> {
    (prop::collection::vec(act(), 1..12), changes(), any::<u64>()).prop_map(
        |(mut acts, last, seed)| {
            // At the end one more change without trouble, so that nothing is left cut off.
            acts.push(Act::Reopen);
            let sim = Sim::default();
            let mut model = run(&sim, &acts, seed);
            let batch = batch_of(&last, &mut model);
            Writer::open(&sim).unwrap().write(&batch).unwrap();
            (sim, model)
        },
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1500))]

    #[test]
    fn what_was_promised_survives_any_stop(
        acts in prop::collection::vec(act(), 1..25),
        seed: u64,
    ) {
        run(&Sim::default(), &acts, seed);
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
        let fine = everything_says_damaged(&sim) || (in_slot && Model::read(&sim).unwrap() == model);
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
        prop_assert!(everything_says_damaged(&sim) || Model::read(&sim).unwrap() == model);
        if same {
            prop_assert_eq!(Model::read(&sim).unwrap(), model);
        }
    }

    #[test]
    fn an_older_file_with_a_newer_part_is_noticed((sim, _) in a_store(), more in changes(), page in 1..3usize) {
        // The disk lost one of the last writes, though it said that it was safe.
        let old = sim.read(DATA).unwrap();
        let mut writer = Writer::open(&sim).unwrap();
        writer.write(&batch_of(&more, &mut Model::default())).unwrap();
        writer.write(&batch_of(&more, &mut Model::default())).unwrap();
        let model = Model::read(&sim).unwrap();
        let mut bytes = sim.read(DATA).unwrap();
        let range = page * PAGE as usize..((page + 1) * PAGE as usize).min(old.len());
prop_assert!(bytes[range.clone()] != old[range.clone()]);
        bytes[range.clone()].copy_from_slice(&old[range]);
        sim.put(DATA, bytes);
        prop_assert!(everything_says_damaged(&sim) || Model::read(&sim).unwrap() == model);
    }
}

fn small_store() -> (Sim, Model) {
    let sim = Sim::default();
    let mut model = Model::default();
    let mut writer = Writer::open(&sim).unwrap();
    for i in 0..5u8 {
        let batch = batch_of(&[(vec![b'a' + i], Some(vec![i; 9]))], &mut model);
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
        Act::Write(vec![(key.into(), Some(value.into())), ("x".into(), None)])
    };
    // Counted once without a stop, then stopped at each step and in each part of a slot.
    let acts = [
        write("a", "1"),
        write("b", "2"),
        Act::Compact,
        write("a", "3"),
    ];
    let sim = Sim::default();
    run(&sim, &acts, 0);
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
                    all.extend(acts.clone());
                    all.push(write("c", "4"));
                    run(&Sim::default(), &all, (after * 100 + part) as u64);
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
    let write = |value: &str| Act::Write(vec![("a".into(), Some(value.into()))]);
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
    let write = |value: &str| Act::Write(vec![(value.into(), Some(value.into()))]);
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

#[test]
fn what_get_shows_stays_when_the_power_fails() {
    for after in 0..8 {
        for seed in 0..50 {
            let (sim, _) = small_store();
            let batch = batch_of(
                &[(b"a".to_vec(), Some(b"new".to_vec()))],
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
        let batch = batch_of(&[(b"a".to_vec(), None)], &mut model);
        Writer::open(&sim).unwrap().write(&batch).unwrap();
        assert_eq!(sim.read(NEW_DATA), None, "after {after} steps");
        assert_eq!(Model::read(&sim).unwrap(), model);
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
    assert_eq!(Model::read(&copy).unwrap(), model);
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
        assert_eq!(Model::read(&sim).unwrap(), model);
        let mut writer = Writer::open(&sim).unwrap();
        let mut after = model.clone();
        writer
            .write(&batch_of(&[(b"z".to_vec(), None)], &mut after))
            .unwrap();
        assert_eq!(Model::read(&sim).unwrap(), after);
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
    assert_eq!(Model::read(&sim).unwrap(), model);
}

#[test]
fn somebody_else_wrote_meanwhile() {
    let (sim, mut model) = small_store();
    let mut one = Writer::open(&sim).unwrap();
    let mut two = Writer::open(&sim).unwrap();
    for i in 0..12u8 {
        let batch = batch_of(&[(vec![i], Some(vec![i]))], &mut model);
        let writer = if i % 3 == 0 { &mut two } else { &mut one };
        writer.refresh().unwrap();
        if i % 5 == 4 {
            writer.compact().unwrap();
        }
        writer.write(&batch).unwrap();
        assert_eq!(Model::read(&sim).unwrap(), model);
    }
}

#[test]
fn the_states_of_a_new_store_never_change() {
    // Files that exist must stay readable: this is the format, byte for byte.
    let sim = Sim::default();
    let mut writer = Writer::open(&sim).unwrap();
    writer
        .write(&batch_of(
            &[(b"milk".to_vec(), Some(b"2".to_vec()))],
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
