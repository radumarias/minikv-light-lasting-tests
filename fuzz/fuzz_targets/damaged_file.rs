//! A right store, then any changes to the bytes of its file. The program must say that it is damaged
//! (and leave it as it is), or give exactly the right answers.
#![no_main]

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use minikv::error::Error;
use minikv::store::{Writer, DATA};
use minikv_testkit::{batch_of, Model, Sim};

#[derive(Arbitrary, Debug)]
enum Do {
    Write(Vec<(u8, Option<Vec<u8>>)>),
    Compact,
}

#[derive(Arbitrary, Debug)]
enum Harm {
    /// Counted from the start, or in one of the four parts of the file.
    Byte {
        part: u8,
        at: u16,
        xor: u8,
    },
    Cut(u16),
    Copy {
        from: u16,
        to: u16,
        len: u8,
    },
    Remove {
        at: u16,
        len: u8,
    },
    Insert {
        at: u16,
        bytes: Vec<u8>,
    },
}

fuzz_target!(|data: (Vec<Do>, Vec<Harm>)| {
    let (acts, harms) = data;
    let sim = Sim::default();
    let mut model = Model::default();
    let mut writer = Writer::open(&sim).unwrap();
    for act in acts {
        match act {
            Do::Write(changes) => {
                let changes: Vec<_> = changes.into_iter().map(|(k, v)| (vec![k % 8], v)).collect();
                writer.write(&batch_of(&changes, &mut model)).unwrap();
            }
            Do::Compact => writer.compact().unwrap(),
        }
    }
    drop(writer);
    let good = sim.read(DATA).unwrap();
    let mut bytes = good.clone();
    for harm in harms {
        let place = |at: u16| at as usize % (bytes.len() + 1);
        match harm {
            Harm::Byte { part, at, xor } => {
                let from = part as usize % 4 * 4096;
                let room = if part % 4 == 3 {
                    bytes.len().saturating_sub(from)
                } else {
                    48
                };
                if let Some(byte) = bytes.get_mut(from + at as usize % room.max(1)) {
                    *byte ^= xor;
                }
            }
            Harm::Cut(at) => bytes.truncate(place(at)),
            Harm::Copy { from, to, len } => {
                let (from, to) = (place(from), place(to));
                let len = (len as usize).min(bytes.len() - from.max(to));
                bytes.copy_within(from..from + len, to);
            }
            Harm::Remove { at, len } => {
                let at = place(at);
                let to = (at + len as usize).min(bytes.len());
                bytes.drain(at..to);
            }
            Harm::Insert { at, bytes: new } => {
                let at = place(at);
                bytes.splice(at..at, new);
            }
        }
    }
    sim.put(DATA, bytes.clone());
    let read = Model::read(&sim);
    match read {
        Ok(there) => assert_eq!(there, model),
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
