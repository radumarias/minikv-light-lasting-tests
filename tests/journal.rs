//! What a node keeps on its disk, on a simulated disk that stops and fails.

use minikv::error::Error;
use minikv::node::journal::{Journal, FILE};
use minikv::store;
use minikv_testkit::journal::{run, JournalAct};
use minikv_testkit::{Seen, Sim, Trouble};
use proptest::prelude::*;

fn act() -> impl Strategy<Value = JournalAct> {
    let trouble = prop_oneof![
        Just(Trouble::Stop),
        Just(Trouble::Fail),
        Just(Trouble::Full)
    ];
    let value = prop::option::weighted(0.8, prop::collection::vec(any::<u8>(), 0..20));
    let changes = prop_oneof![
        8 => prop::collection::vec((any::<u8>(), value.clone()), 0..5),
        1 => prop::collection::vec((any::<u8>(), value), 60..150),
    ];
    let instead_of = prop_oneof![2 => Just(0usize), 1 => 0..8usize, 1 => 0..200usize];
    prop_oneof![
        8 => (instead_of, prop::bool::weighted(0.2), changes).prop_map(
            |(instead_of, new_term, changes)| JournalAct::Entries { instead_of, new_term, changes }
        ),
        4 => (0..6usize).prop_map(JournalAct::Settle),
        1 => (0..200usize).prop_map(JournalAct::Settle),
        1 => any::<usize>().prop_map(JournalAct::Vote),
        1 => any::<u8>().prop_map(JournalAct::Know),
        1 => Just(JournalAct::Reopen),
        2 => (0..5usize, trouble, any::<usize>(), any::<bool>()).prop_map(
            |(after, what, part, power)| JournalAct::Trouble { after, what, part, power }
        ),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 600, ..ProptestConfig::default() })]

    #[test]
    fn what_was_written_stays(acts in prop::collection::vec(act(), 1..30), seed in any::<u64>()) {
        let sim = Sim::default();
        let kept = run(&sim, &acts, seed);
        // A copy is an ordinary store with what this node knows.
        // All that ends does so later.
        let copy = Sim::default();
        copy.set_clock(0);
        sim.set_clock(0);
        let list = store::list(&sim).unwrap().unwrap();
        list.write_copy(&copy).unwrap();
        let seen = Seen::read(&copy).unwrap();
        prop_assert_eq!(seen.pairs, kept.pairs());
        let journal = Journal::open(sim, || unreachable!()).unwrap();
        prop_assert_eq!(seen.writes, journal.writes_up_to(journal.settled()));
        prop_assert_eq!(list.writes(), seen.writes);
    }

    #[test]
    fn every_wrong_byte_is_noticed(
        acts in prop::collection::vec(act(), 1..12),
        at in any::<prop::sample::Index>(),
        xor in 1..=255u8,
        cut in any::<bool>(),
    ) {
        let sim = Sim::default();
        let kept = run(&sim, &acts, 1);
        let good = sim.read(FILE).unwrap();
        let mut bad = good.clone();
        let at = at.index(bad.len());
        match cut {
            true => bad.truncate(at),
            false => bad[at] ^= xor,
        }
        sim.put(FILE, bad.clone());
        let noticed = |e| matches!(e, Some(Error::DamagedNode(_)));
        // Rubbish behind the end may be there after a stop. It says nothing.
        match Journal::open(sim.clone(), || unreachable!()) {
            Ok(journal) => kept.check(&journal),
            Err(e) => {
                prop_assert!(noticed(Some(e)));
                prop_assert!(noticed(store::get(&sim, b"k").err()));
                prop_assert!(noticed(store::list(&sim).err()));
                prop_assert_eq!(sim.read(FILE).unwrap(), bad);
            }
        }
    }
}
