//! The right file of a node, then any changes to its bytes. The program must say that it is damaged (and
//! leave it as it is), or know exactly what was kept.
#![no_main]

mod harm;

use arbitrary::Arbitrary;
use harm::Harm;
use libfuzzer_sys::fuzz_target;
use minikv::error::Error;
use minikv::node::journal::{Journal, FILE};
use minikv::store;
use minikv_testkit::journal::{run, JournalAct};
use minikv_testkit::Sim;

#[derive(Arbitrary, Debug)]
enum Do {
    Entries(u8, bool, Vec<(u8, Option<Vec<u8>>)>),
    Settle(u8),
    Vote(u8),
    Know(u8),
    Reopen,
}

fuzz_target!(|data: (Vec<Do>, Vec<Harm>)| {
    let (acts, harms) = data;
    let acts = acts.into_iter().map(|act| match act {
        Do::Entries(instead_of, new_term, changes) => JournalAct::Entries {
            instead_of: instead_of as usize,
            new_term,
            changes,
        },
        Do::Settle(more) => JournalAct::Settle(more as usize),
        Do::Vote(node) => JournalAct::Vote(node as usize),
        Do::Know(id) => JournalAct::Know(id),
        Do::Reopen => JournalAct::Reopen,
    });
    let acts: Vec<JournalAct> = acts.take(20).collect();
    let sim = Sim::default();
    let kept = run(&sim, &acts, 0);
    let good = sim.read(FILE).unwrap();
    let mut bytes = good.clone();
    harms.iter().for_each(|harm| harm.apply(&mut bytes));
    sim.put(FILE, bytes.clone());
    match Journal::open(sim.clone(), || unreachable!()) {
        Ok(journal) => kept.check(&journal),
        Err(Error::DamagedNode(_)) => {
            assert!(bytes != good);
            assert!(matches!(store::list(&sim), Err(Error::DamagedNode(_))));
            assert!(sim.read(FILE).unwrap() == bytes);
        }
        Err(e) => panic!("{e}"),
    }
});
