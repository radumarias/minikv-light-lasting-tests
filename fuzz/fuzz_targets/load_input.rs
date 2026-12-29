//! Any bytes as the input of `load`, in pieces of any size: the answers and the store must be what a
//! second, much simpler reading of the same lines says.
#![no_main]

use libfuzzer_sys::fuzz_target;
use minikv::cli;
use minikv::error::Error;
use minikv_testkit::{Model, Sim};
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
#[allow(clippy::type_complexity)]
fn simple(line: &[u8]) -> Option<Option<(Vec<u8>, Option<Vec<u8>>)>> {
    let mut words = line.splitn(3, |&b| b == b' ');
    let right = |key: &[u8]| (1..=1024).contains(&key.len());
    match (words.next()?, words.next(), words.next()) {
        (b"compact", None, None) => Some(None),
        (b"del", Some(key), None) if right(key) => Some(Some((key.into(), None))),
        (b"put", Some(key), Some(value)) if right(key) && value.len() <= 1_000_000 => {
            Some(Some((key.into(), Some(value.into()))))
        }
        _ => None,
    }
}

fuzz_target!(|data: (Vec<u8>, &[u8])| {
    let (mut sizes, input) = data;
    sizes.push(255);
    let mut model = Model::default();
    let mut answers = String::new();
    let mut code = 0;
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
            Some(Some((key, Some(value)))) => model.put(&key, &value),
            Some(Some((key, None))) => model.del(&key),
            Some(None) => {}
        }
        answers += &format!("ok {}\n", model.writes);
    }

    let sim = Sim::default();
    let mut out = Vec::new();
    let mut pieces = Pieces {
        rest: input,
        sizes,
        turn: 0,
    };
    let ended = cli::load(&sim, &mut pieces, &mut out);
    match code {
        0 => ended.unwrap(),
        _ => assert!(matches!(ended, Err(Error::Usage(_)))),
    }
    assert_eq!(String::from_utf8(out).unwrap(), answers);
    assert_eq!(Model::read(&sim).unwrap(), model);
});
