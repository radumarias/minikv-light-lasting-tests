//! Any bytes as the input of `load` and of `batch`, in pieces of any size: the answers and the store
//! must be what a second, much simpler reading of the same lines says.
#![no_main]

use libfuzzer_sys::fuzz_target;
use minikv::cli;
use minikv::error::Error;
use minikv::folder::Folder;
use minikv::store::Writer;
use minikv_testkit::{batch_of, Model, Seen, Sim, To};
use std::io::Read;

struct Pieces<'a> {
    rest: &'a [u8],
    sizes: Vec<u8>,
    turn: usize,
}

impl Read for Pieces<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let size = 1 + self.sizes[self.turn % self.sizes.len()] as usize;
        self.turn += 1;
        let n = size.min(buf.len()).min(self.rest.len());
        buf[..n].copy_from_slice(&self.rest[..n]);
        self.rest = &self.rest[n..];
        Ok(n)
    }
}

/// `None` for a wrong line. `Some(None)` for compact.
fn simple(line: &[u8]) -> Option<Option<(Vec<u8>, To)>> {
    if line.len() > 4 + 1024 + 1 + 1_000_000 + 5 + 10 {
        return None;
    }
    let mut words = line.splitn(3, |&b| b == b' ');
    let right = |key: &[u8]| (1..=1024).contains(&key.len());
    match (words.next()?, words.next(), words.next()) {
        (b"compact", None, None) => Some(None),
        (b"del", Some(key), None) if right(key) => Some(Some((key.into(), To::Del))),
        (b"put", Some(key), Some(value)) if right(key) => {
            let words: Vec<&[u8]> = value.split(|&b| b == b' ').collect();
            let (value, to) = match &words[..] {
                // At least one word in front of `ttl`, which may be empty.
                [before @ .., b"ttl", digits]
                    if !before.is_empty()
                        && !digits.is_empty()
                        && digits.iter().all(|d| (b'0'..=b'9').contains(d)) =>
                {
                    let mut seconds = 0u64;
                    for digit in digits.iter() {
                        let digit = (digit - b'0') as u64;
                        seconds = seconds.saturating_mul(10).saturating_add(digit);
                    }
                    if !(1..=1_000_000_000).contains(&seconds) {
                        return None;
                    }
                    let value = before.join(&b' ');
                    (value.clone(), To::PutFor(value, seconds))
                }
                _ => (value.to_vec(), To::Put(value.to_vec())),
            };
            (value.len() <= 1_000_000).then_some(Some((key.into(), to)))
        }
        _ => None,
    }
}

fuzz_target!(|data: (Vec<u8>, &[u8])| {
    let (mut sizes, input) = data;
    sizes.push(255);
    let sim = Sim::default();
    // Half of the time, the store makes itself small after nearly every change.
    let small_file = [1_000_000, 12_400][sizes[0] as usize % 2];
    sim.set_small_file(small_file);
    let mut model = Model::default();
    let mut answers = String::new();
    let mut code = 0;
    let mut compacts = 0;
    let mut lines: Vec<&[u8]> = input.split(|&b| b == b'\n').collect();
    if lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    for line in lines {
        match simple(line) {
            None => {
                code = 2;
                break;
            }
            Some(Some((key, to))) => {
                batch_of(&sim, &[(key, to)], &mut model);
            }
            Some(None) => {
                compacts += 1;
                model.compact(sim.now());
            }
        }
        answers += &format!("ok {}\n", model.writes);
    }

    let mut out = Vec::new();
    let mut pieces = Pieces {
        rest: input,
        sizes: sizes.clone(),
        turn: 0,
    };
    let ended = cli::load(&sim, &mut pieces, &mut out);
    match code {
        0 => ended.unwrap(),
        _ => assert!(matches!(ended, Err(Error::Usage(_)))),
    }
    assert_eq!(String::from_utf8(out).unwrap(), answers);
    assert_eq!(Seen::read(&sim).unwrap(), model.seen(&sim));
    model.check_all_ends(&sim);

    // The same lines as a batch: all of it, or nothing.
    let mut pieces = Pieces {
        rest: input,
        sizes,
        turn: 0,
    };
    let batch = cli::read_batch(&mut pieces);
    if code == 0 && compacts == 0 {
        let sim = Sim::default();
        sim.set_small_file(small_file);
        let mut writer = Writer::open(&sim).unwrap();
        writer.write(&batch.unwrap()).unwrap();
        assert_eq!(writer.writes(), model.writes);
        assert_eq!(Seen::read(&sim).unwrap(), model.seen(&sim));
    } else {
        assert!(matches!(batch, Err(Error::Usage(_))));
    }
});
