//! The lines that a client sends to a node, and the answers.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use crate::cli::{self, Line, MAX_LINE};
use crate::format::{MAX_KEY, MAX_VALUE};
use crate::node::message::{Answer, Op};

/// So much of what a client sent without waiting is done together.
const MAX_OPS: usize = 1000;
const MAX_BYTES: usize = 256 << 10;

/// The longest right line with a `swap`.
pub const MAX_SWAP: usize = "swap ".len() + MAX_KEY + 2 * (" ".len() + MAX_VALUE);

/// The next thing to do for a client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Work {
    /// Only writes, or only `get`s, in their order.
    Ops(Vec<Op>),
    /// A line that isn't right, and why.
    Wrong(String),
}

/// Makes lines out of what comes in, and work out of the lines.
#[derive(Default)]
pub struct Lines {
    buf: Vec<u8>,
    /// Where the next line starts.
    from: usize,
    /// No line break in front of this.
    searched: usize,
    /// The line is too long already. Nothing of it is kept.
    too_long: bool,
    /// Was read, but belongs to the work after the next one.
    read: Option<Result<Op, String>>,
}

pub fn parse(line: &[u8]) -> Result<Op, String> {
    let parsed = match line {
        [b'g', b'e', b't', b' ', key @ ..] => {
            if key.contains(&b' ') {
                return Err("there is a space in the key of a get".into());
            }
            cli::sizes_fit(key, b"").map(|()| Op::Get(key.into()))
        }
        [b's', b'w', b'a', b'p', b' ', rest @ ..] => {
            let mut parts = rest.splitn(3, |b| *b == b' ');
            let (Some(key), Some(old), Some(new)) = (parts.next(), parts.next(), parts.next())
            else {
                return Err("a swap needs a key, the old value and the new one".into());
            };
            cli::sizes_fit(key, old)
                .and_then(|()| cli::sizes_fit(key, new))
                .map(|()| Op::Swap(key.into(), old.into(), new.into()))
        }
        [b'p', b'u', b't', b' ', ..] | [b'd', b'e', b'l', b' ', ..] => {
            cli::parse_line(line).map(|line| match line {
                Line::Put(key, value, seconds) => Op::Put(key.into(), value.into(), seconds),
                Line::Del(key) => Op::Del(key.into()),
                Line::Compact => unreachable!("it starts with something else"),
            })
        }
        _ => {
            return Err(
                "it is none of: put K V, put K V ttl SECONDS, del K, swap K OLD NEW, get K".into(),
            )
        }
    };
    parsed.map_err(|e| e.to_string())
}

impl Lines {
    pub fn add(&mut self, bytes: &[u8]) {
        self.buf.drain(..self.from);
        self.searched -= self.from;
        self.from = 0;
        self.buf.extend_from_slice(bytes);
    }

    /// `None` if there is no whole line. A line that was cut off never comes.
    fn next(&mut self) -> Option<Result<Op, String>> {
        if let Some(read) = self.read.take() {
            return Some(read);
        }
        let new = &self.buf[self.searched..];
        let Some(len) = new.iter().position(|b| *b == b'\n') else {
            self.searched = self.buf.len();
            let most = match self.buf[self.from..].starts_with(b"swap ") {
                true => MAX_SWAP,
                false => MAX_LINE,
            };
            if self.searched - self.from > most {
                self.too_long = true;
            }
            if self.too_long {
                self.from = self.searched;
            }
            return None;
        };
        let line = self.from..self.searched + len;
        self.from = line.end + 1;
        self.searched = self.from;
        if std::mem::take(&mut self.too_long) {
            return Some(Err("it is too long".into()));
        }
        Some(parse(&self.buf[line]))
    }

    /// `None` until more comes in.
    pub fn work(&mut self) -> Option<Work> {
        let (mut ops, mut bytes) = (Vec::<Op>::new(), 0);
        while ops.len() < MAX_OPS && bytes < MAX_BYTES {
            let Some(next) = self.next() else {
                break;
            };
            match next {
                Ok(op) if ops.first().is_none_or(|o| o.is_get() == op.is_get()) => {
                    bytes += op.bytes();
                    ops.push(op);
                }
                Err(why) if ops.is_empty() => return Some(Work::Wrong(why)),
                other => {
                    self.read = Some(other);
                    break;
                }
            }
        }
        (!ops.is_empty()).then_some(Work::Ops(ops))
    }
}

pub const RETRY: &[u8] = b"retry\n";

pub fn add_answer(to: &mut Vec<u8>, answer: &Answer) {
    match answer {
        Answer::Ok(number) => to.extend_from_slice(format!("ok {number}\n").as_bytes()),
        Answer::Value(value) => {
            for part in [b"value ", &value[..], b"\n"] {
                to.extend_from_slice(part);
            }
        }
        Answer::Missing => to.extend_from_slice(b"none\n"),
        Answer::No => to.extend_from_slice(b"no\n"),
    }
}

/// So many bytes at most are added for it.
pub fn answer_len(answer: &Answer) -> usize {
    match answer {
        Answer::Value(value) => b"value \n".len() + value.len(),
        Answer::Ok(_) => b"ok \n".len() + 20,
        Answer::Missing => b"none\n".len(),
        Answer::No => b"no\n".len(),
    }
}

/// Answers that a client didn't read yet. It may send many lines before it reads the first answer, so
/// they wait here, and only a really big heap of them makes its next lines wait too.
pub struct Unread {
    heap: Mutex<Heap>,
    changed: Condvar,
    /// How much it is for all clients together.
    all: Arc<AtomicUsize>,
}

#[derive(Default)]
struct Heap {
    parts: VecDeque<Vec<u8>>,
    bytes: usize,
    /// No more will come.
    ended: bool,
    /// Nobody will read them.
    gone: bool,
}

const MAX_UNREAD: usize = 4 << 20;
/// With more than this for all clients together, a client gets its next answers only when it has read the
/// ones before.
const MAX_UNREAD_OF_ALL: usize = 64 << 20;

impl Drop for Unread {
    fn drop(&mut self) {
        let left = self.heap().bytes;
        self.all.fetch_sub(left, Relaxed);
    }
}

impl Unread {
    pub fn new(all: Arc<AtomicUsize>) -> Unread {
        Unread {
            heap: Mutex::default(),
            changed: Condvar::new(),
            all,
        }
    }

    fn heap(&self) -> MutexGuard<'_, Heap> {
        self.heap.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Waits while there are too many. No if the client is gone. This comes before the next lines are
    /// done, because their answers are in memory from then on.
    pub fn wait_for_room(&self) -> bool {
        let full = |heap: &mut Heap| {
            let much = self.all.load(Relaxed) >= MAX_UNREAD_OF_ALL;
            let most = if much { 1 } else { MAX_UNREAD };
            heap.bytes >= most && !heap.gone
        };
        let heap = self.changed.wait_while(self.heap(), full);
        !heap.unwrap_or_else(|e| e.into_inner()).gone
    }

    pub fn add(&self, answers: Vec<u8>) {
        let mut heap = self.heap();
        heap.bytes += answers.len();
        self.all.fetch_add(answers.len(), Relaxed);
        heap.parts.push_back(answers);
        self.changed.notify_all();
    }

    pub fn end(&self) {
        self.heap().ended = true;
        self.changed.notify_all();
    }

    pub fn is_empty(&self) -> bool {
        self.heap().bytes == 0
    }

    pub fn wait_until_sent(&self) {
        let waiting = |heap: &mut Heap| heap.bytes > 0 && !heap.gone;
        drop(self.changed.wait_while(self.heap(), waiting));
    }

    /// Hands over all answers until the end, or until one can't be sent.
    pub fn send(&self, mut send: impl FnMut(&[u8]) -> bool) {
        loop {
            let nothing = |heap: &mut Heap| heap.parts.is_empty() && !heap.ended;
            let heap = self.changed.wait_while(self.heap(), nothing);
            let mut heap = heap.unwrap_or_else(|e| e.into_inner());
            let Some(part) = heap.parts.pop_front() else {
                return;
            };
            drop(heap);
            let sent = send(&part);
            let mut heap = self.heap();
            heap.bytes -= part.len();
            self.all.fetch_sub(part.len(), Relaxed);
            heap.gone |= !sent;
            self.changed.notify_all();
            if !sent {
                return;
            }
        }
    }
}
