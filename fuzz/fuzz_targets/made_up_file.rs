//! A file nobody stored, but with right checksums, so that the checks behind them get their turn: any
//! lengths, any order, any numbers. No panic, no endless loop, and one clear answer: damaged, or a
//! store that goes on working.
#![no_main]

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use minikv::crc;
use minikv::error::Error;
use minikv::format::{State, LOG_START, NAME, STATE_LEN};
use minikv::repair::repair;
use minikv::store::DATA;
use minikv_testkit::{batch_of, Model, Seen, Sim, To};

#[derive(Arbitrary, Debug)]
enum Part {
    Put {
        key: Vec<u8>,
        value: Vec<u8>,
    },
    PutUntil {
        key: Vec<u8>,
        value: Vec<u8>,
        until: u64,
    },
    Del {
        key: Vec<u8>,
    },
    /// A `put` that is a write of its own, like a line of `load`.
    Own {
        key: Vec<u8>,
        value: Vec<u8>,
    },
    /// How far the two numbers are from the right ones.
    End {
        groups: i8,
        writes: i8,
    },
    Any(Vec<u8>),
}

#[derive(Arbitrary, Debug)]
struct Made {
    parts: Vec<Part>,
    /// Which end the newest slot names, counted from the last one.
    newest: u8,
    slots: [Option<(u8, u8)>; 2],
    tail: Vec<u8>,
}

fuzz_target!(|made: Made| {
    let mut log = Vec::new();
    let mut check = crc::START;
    let mut states = vec![State::EMPTY];
    let mut changes = 0;
    for part in &made.parts {
        let from = log.len();
        let last = *states.last().unwrap();
        let mut end = None;
        match part {
            Part::Put { key, value } => {
                log.push(1);
                log.extend_from_slice(&(key.len() as u16).to_le_bytes());
                log.extend_from_slice(&(value.len() as u32).to_le_bytes());
                log.extend_from_slice(key);
                log.extend_from_slice(value);
                changes += 1;
            }
            Part::Own { key, value } => {
                log.push(9);
                log.extend_from_slice(&(key.len() as u16).to_le_bytes());
                log.extend_from_slice(&(value.len() as u32).to_le_bytes());
                log.extend_from_slice(key);
                log.extend_from_slice(value);
                changes += 1;
            }
            Part::PutUntil { key, value, until } => {
                log.push(4);
                log.extend_from_slice(&(key.len() as u16).to_le_bytes());
                log.extend_from_slice(&(value.len() as u32).to_le_bytes());
                log.extend_from_slice(&until.to_le_bytes());
                log.extend_from_slice(key);
                log.extend_from_slice(value);
                changes += 1;
            }
            Part::Del { key } => {
                log.push(2);
                log.extend_from_slice(&(key.len() as u16).to_le_bytes());
                log.extend_from_slice(key);
                changes += 1;
            }
            Part::End { groups, writes } => {
                let groups = (last.groups + 1).wrapping_add_signed(*groups as i64);
                let writes = (last.writes + changes).wrapping_add_signed(*writes as i64);
                log.push(3);
                log.extend_from_slice(&groups.to_le_bytes());
                log.extend_from_slice(&writes.to_le_bytes());
                changes = 0;
                end = Some((groups, writes));
            }
            Part::Any(bytes) => log.extend_from_slice(bytes),
        }
        check = crc::update(check, &log[from..]);
        log.extend_from_slice(&check.to_le_bytes());
        if let Some((groups, writes)) = end {
            if groups > 1 << 60 || writes > 1 << 60 {
                return;
            }
            let end = LOG_START + log.len() as u64;
            states.push(State {
                groups,
                writes,
                end,
                check,
            });
        }
    }
    let newest = states.len() - 1 - made.newest as usize % states.len();
    let mut file = vec![0; LOG_START as usize];
    file[..NAME.len()].copy_from_slice(NAME);
    for state in [states[newest.saturating_sub(1)], states[newest]] {
        file[state.slot_at() as usize..][..STATE_LEN].copy_from_slice(&state.to_bytes());
    }
    for (slot, harm) in made.slots.iter().enumerate() {
        if let Some((at, xor)) = harm {
            file[4096 * (slot + 1) + *at as usize % STATE_LEN] ^= xor;
        }
    }
    file.extend(log);
    file.extend(&made.tail);

    let sim = Sim::default();
    sim.put(DATA, file.clone());
    let mut read = Seen::read(&sim);
    if matches!(read, Err(Error::Damaged(_))) {
        match repair(&sim) {
            Ok(done) => {
                read = Seen::read(&sim);
                assert_eq!(read.as_ref().unwrap().writes, done.writes);
                assert!(sim.read("minikv.data.damaged-1") == Some(file));
            }
            Err(Error::Refused(_)) => assert_eq!(sim.all().len(), 1),
            Err(e) => panic!("{e}"),
        }
    }
    match read {
        Ok(mut seen) => {
            let change = (b"k".to_vec(), To::Put(b"v".to_vec()));
            let batch = batch_of(&sim, &[change], &mut Model::default());
            seen.writes += 1;
            seen.pairs.insert(b"k".to_vec(), b"v".to_vec());
            seen.kept.insert(b"k".to_vec(), b"v".to_vec());
            let mut writer = minikv::store::Writer::open(&sim).unwrap();
            writer.write(&batch).unwrap();
            assert_eq!(Seen::read(&sim).unwrap(), seen);
            writer.compact().unwrap();
            seen.kept = seen.pairs.clone();
            assert_eq!(Seen::read(&sim).unwrap(), seen);
        }
        Err(Error::Damaged(_)) => {}
        Err(e) => panic!("{e}"),
    }
});
