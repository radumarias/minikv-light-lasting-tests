//! A right store, then any changes to the bytes of its file, then `repair`: the store has to be exactly as it
//! was after the last write in front of the first wrong byte, and the damaged file is still there. After that,
//! more writes and more damage.
#![no_main]

mod harm;

use arbitrary::Arbitrary;
use harm::Harm;
use libfuzzer_sys::fuzz_target;
use minikv::folder::Folder;
use minikv::store::NEW_DATA;
use minikv_testkit::repair::{nothing_is_lost, History};
use minikv_testkit::To;

#[derive(Arbitrary, Debug)]
enum Do {
    /// The number: 0 deletes, from 200 on the key ends after so many seconds.
    Write(Vec<(u8, u8, Vec<u8>)>, bool),
    Compact,
    Clock(i16),
    /// Something that `compact` left.
    Left(Vec<u8>),
}

fuzz_target!(|rounds: Vec<(Vec<Do>, Vec<Harm>)>| {
    let mut history = History::default();
    for (acts, harms) in rounds.into_iter().take(4) {
        let mut left = None;
        for act in acts {
            match act {
                Do::Write(changes, as_lines) => {
                    let to = |kind, value| match kind {
                        0 => To::Del,
                        1..200 => To::Put(value),
                        _ => To::PutFor(value, kind as u64 - 199),
                    };
                    let changes: Vec<_> = changes
                        .into_iter()
                        .map(|(key, kind, value)| (vec![key % 8], to(kind, value)))
                        .collect();
                    history.write(&changes, as_lines);
                }
                Do::Compact => history.compact(),
                Do::Clock(ms) => {
                    let sim = &history.sim;
                    sim.set_clock(sim.now().saturating_add_signed(ms.into()));
                }
                Do::Left(bytes) => left = Some(bytes),
            }
        }
        if let Some(bytes) = left {
            history.sim.put(NEW_DATA, bytes);
        }
        let mut bytes = history.data();
        harms.iter().for_each(|harm| harm.apply(&mut bytes));
        let before = history.sim.all();
        if !history.damage_and_repair(bytes) {
            return;
        }
        for (name, bytes) in before.into_iter().filter(|(name, _)| name != "minikv.data") {
            nothing_is_lost(&history.sim, &[(name, bytes)].into());
        }
    }
});
