//! Any bytes from a client of a node, in pieces of any size: what there is to do must be what a second,
//! much simpler reading of the same lines says.
#![no_main]

use libfuzzer_sys::fuzz_target;
use minikv::node::client::{Lines, Work};
use minikv::node::message::Op;

/// `None` for a wrong line.
fn simple(line: &[u8]) -> Option<Op> {
    let words: Vec<&[u8]> = line.split(|&b| b == b' ').collect();
    let right = |key: &[u8]| (1..=1024).contains(&key.len());
    match &words[..] {
        [b"get", key] if right(key) => Some(Op::Get(key.to_vec())),
        [b"del", key] if right(key) => Some(Op::Del(key.to_vec())),
        [b"swap", key, old, new @ ..] if right(key) && !new.is_empty() => {
            let new = new.join(&b' ');
            let right = old.len() <= 1_000_000 && new.len() <= 1_000_000;
            right.then(|| Op::Swap(key.to_vec(), old.to_vec(), new))
        }
        [b"put", key, value @ ..] if right(key) && !value.is_empty() => {
            let (mut value, mut seconds) = (value, None);
            if let [_, .., b"ttl", digits] = value {
                if !digits.is_empty() && digits.iter().all(u8::is_ascii_digit) {
                    let zeros = digits.iter().take_while(|digit| **digit == b'0').count();
                    let digits = std::str::from_utf8(&digits[zeros..]).unwrap();
                    let number = digits.parse().ok().filter(|n| *n <= 1_000_000_000)?;
                    seconds = Some(number);
                    value = &value[..value.len() - 2];
                }
            }
            let value = value.join(&b' ');
            (value.len() <= 1_000_000).then(|| Op::Put(key.to_vec(), value, seconds))
        }
        _ => None,
    }
}

fuzz_target!(|data: (Vec<u8>, bool, &[u8])| {
    let (mut sizes, long, input) = data;
    sizes.push(255);
    // Now and then a line that is really long.
    let mut input = input.to_vec();
    if long {
        if let Some(at) = input.iter().position(|b| *b == b'~') {
            let len = 1_000_000 + sizes[0] as usize * 8;
            input.splice(at..=at, std::iter::repeat_n(b'x', len));
        }
    }
    let mut expected: Vec<Option<Op>> = input.split(|b| *b == b'\n').map(simple).collect();
    // What stands behind the last line break is no line.
    expected.pop();

    let mut lines = Lines::default();
    let mut got = Vec::new();
    let mut rest = &input[..];
    let mut turn = 0;
    while !rest.is_empty() {
        let mut size = 1 + sizes[turn % sizes.len()] as usize;
        if input.len() > 100_000 {
            size *= 1000;
        }
        turn += 1;
        let (piece, more) = rest.split_at(size.min(rest.len()));
        rest = more;
        lines.add(piece);
        while let Some(work) = lines.work() {
            match work {
                Work::Wrong(why) => {
                    assert!(!why.contains('\n'));
                    got.push(None);
                }
                Work::Ops(ops) => {
                    assert!(!ops.is_empty());
                    assert!(ops.iter().all(|op| op.is_get() == ops[0].is_get()));
                    got.extend(ops.into_iter().map(Some));
                }
            }
        }
        // Nothing waits that is there already.
        let breaks = input[..input.len() - rest.len()]
            .iter()
            .filter(|b| **b == b'\n');
        assert_eq!(got.len(), breaks.count());
    }
    assert!(got == expected);
});
