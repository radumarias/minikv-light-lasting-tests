//! A right store, then any changes to the bytes of its file. The program must say that it is damaged
//! (and leave it as it is), or give exactly the right answers.
#![no_main]

mod harm;

use arbitrary::Arbitrary;
use harm::Harm;
use libfuzzer_sys::fuzz_target;
use minikv::error::Error;
use minikv::folder::Folder;
use minikv::store::{self, Writer, DATA};
use minikv_testkit::{batch_of, lines_of, Model, Seen, Sim, To};

#[derive(Arbitrary, Debug)]
enum Do {
    /// The number: 0 deletes, from 200 on the key ends after so many seconds.
    Write(Vec<(u8, u8, Vec<u8>)>),
    /// The same as lines of `load`.
    Lines(Vec<(u8, u8, Vec<u8>)>),
    Compact,
    Clock(i16),
}

fuzz_target!(|data: (Vec<Do>, Vec<Harm>)| {
    let (acts, harms) = data;
    let sim = Sim::default();
    let mut model = Model::default();
    let mut writer = Writer::open(&sim).unwrap();
    for act in acts {
        let as_lines = matches!(act, Do::Lines(_));
        match act {
            Do::Write(changes) | Do::Lines(changes) => {
                let to = |kind, value| match kind {
                    0 => To::Del,
                    1..200 => To::Put(value),
                    _ => To::PutFor(value, kind as u64 - 199),
                };
                let changes: Vec<_> = changes
                    .into_iter()
                    .map(|(key, kind, value)| (vec![key % 8], to(kind, value)))
                    .collect();
                let batch = if as_lines {
                    lines_of(&sim, &changes, &mut model)
                } else {
                    batch_of(&sim, &changes, &mut model)
                };
                writer.write(&batch).unwrap();
            }
            Do::Compact => {
                model.compact(sim.now());
                writer.compact().unwrap();
            }
            Do::Clock(ms) => sim.set_clock(sim.now().saturating_add_signed(ms.into())),
        }
    }
    drop(writer);
    let good = sim.read(DATA).unwrap();
    let mut bytes = good.clone();
    harms.iter().for_each(|harm| harm.apply(&mut bytes));
    sim.put(DATA, bytes.clone());
    let read = Seen::read(&sim);
    match read {
        Ok(there) => {
            assert_eq!(there, model.seen(&sim));
            let copy = Sim::default();
            copy.set_clock(sim.now());
            let list = store::list(&sim).unwrap().unwrap();
            list.write_copy(&copy).unwrap();
            let mut copied = model.clone();
            copied.compact(sim.now());
            assert_eq!(Seen::read(&copy).unwrap(), copied.seen(&copy));
            model.check_all_ends(&sim);
        }
        Err(Error::Damaged(_)) => {
            assert!(bytes != good);
            assert!(matches!(
                Writer::open(&sim).map(|_| ()),
                Err(Error::Damaged(_))
            ));
            assert!(sim.read(DATA).unwrap() == bytes);
        }
        Err(e) => panic!("{e}"),
    }
});
