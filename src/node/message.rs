//! What the nodes say to each other, and its bytes.
//!
//! On a connection, each message has its length in front (4 bytes) and a checksum (8 bytes).

use crate::crc;
use crate::format::{Time, MAX_KEY, MAX_VALUE};
use crate::node::journal::{add_block, add_u64s, Bytes, Entry, Pos, What};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub from: usize,
    /// The first [`Who::id`](super::journal::Who::id) that the sender heard of each node.
    pub known: Vec<u64>,
    /// The id of the sender itself.
    pub id: u64,
    /// Whether the sender takes part already.
    pub sure: bool,
    /// The number of the sender's group, or 0 if it doesn't know it yet.
    pub group: u64,
    pub body: Body,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Body {
    /// From a node that isn't sure yet that it was never here: what do you know?
    Hello,
    /// How far the sender's promises go.
    Welcome {
        term: u64,
        last: Pos,
    },
    /// Vote for me in this term. If it is only a `trial`, nobody promises anything.
    AskVote {
        trial: bool,
        term: u64,
        last: Pos,
    },
    /// For a no, `term` is the one of the voter.
    Vote {
        trial: bool,
        term: u64,
        yes: bool,
    },
    /// These entries come behind `before`. `settled`: up to here the list counts.
    Append {
        term: u64,
        beat: u64,
        before: Pos,
        settled: u64,
        entries: Vec<Sent>,
    },
    /// `yes`: my list is like yours up to `index`. No: try again behind `index`. `whole`: I don't have what
    /// you think I passed on, so send me everything.
    Appended {
        term: u64,
        beat: u64,
        yes: bool,
        whole: bool,
        index: u64,
    },
    /// I'm still the leader. `clock` is its clock.
    Beat {
        term: u64,
        beat: u64,
        settled: u64,
        clock: u64,
    },
    /// I don't want to be the leader any more. You have everything, so ask for votes at once.
    Lead {
        term: u64,
    },
    /// As far as I know, my list is like yours up to `index`.
    Beaten {
        term: u64,
        beat: u64,
        index: u64,
    },
    /// Do this for me, but only if you are the leader of this term and your clock said no more than `until`
    /// when this came.
    Forward {
        term: u64,
        number: u64,
        until: u64,
        ops: Vec<Op>,
    },
    Done {
        number: u64,
        reply: Reply,
    },
}

/// An entry on its way to another node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sent {
    New(Entry),
    /// The other node passed it on itself, so it has it: which `Forward` it was, and which of its ops. Only
    /// when the key ends is up to the leader.
    Yours {
        term: u64,
        number: u64,
        op: u32,
        until: Option<Time>,
    },
}

/// What a client wants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// With a number, the key ends so many seconds after this is carried out.
    Put(Vec<u8>, Vec<u8>, Option<u64>),
    Del(Vec<u8>),
    Get(Vec<u8>),
    /// The key, the value that it must have, and the new one.
    Swap(Vec<u8>, Vec<u8>, Vec<u8>),
}

impl Op {
    pub fn bytes(&self) -> usize {
        match self {
            Op::Put(key, value, _) => key.len() + value.len(),
            Op::Del(key) | Op::Get(key) => key.len(),
            Op::Swap(key, old, new) => key.len() + old.len() + new.len(),
        }
    }

    pub fn is_get(&self) -> bool {
        matches!(self, Op::Get(_))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Ok(u64),
    Value(Vec<u8>),
    Missing,
    /// To a `swap`: the key had another value, or none.
    No,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    /// To the first ones of what was asked, at least to one. The others weren't looked at.
    Answers(Vec<Answer>),
    /// To `get`s: whoever has the list settled up to this entry can answer them.
    SettledAt(u64),
    /// Nobody knows whether it was done.
    Unknown,
    /// It wasn't done and never will be.
    Refused,
}

fn add_pos(to: &mut Vec<u8>, pos: Pos) {
    add_u64s(to, &[pos.term, pos.index]);
}

fn add_option(to: &mut Vec<u8>, number: Option<u64>) {
    to.push(number.is_some() as u8);
    add_u64s(to, number.as_slice());
}

fn option(from: &mut Bytes<'_>) -> Option<Option<u64>> {
    Some(match from.flag()? {
        true => Some(from.u64()?),
        false => None,
    })
}

fn add_list<T>(to: &mut Vec<u8>, list: &[T], add: impl Fn(&mut Vec<u8>, &T)) {
    to.extend_from_slice(&(list.len() as u32).to_le_bytes());
    for one in list {
        add(to, one);
    }
}

fn list<'a, T>(from: &mut Bytes<'a>, one: impl Fn(&mut Bytes<'a>) -> Option<T>) -> Option<Vec<T>> {
    (0..from.u32()?).map(|_| one(from)).collect()
}

fn key(from: &mut Bytes<'_>) -> Option<Vec<u8>> {
    let key = from.block()?;
    (1..=MAX_KEY).contains(&key.len()).then(|| key.to_vec())
}

fn value(from: &mut Bytes<'_>) -> Option<Vec<u8>> {
    let value = from.block()?;
    (value.len() <= MAX_VALUE).then(|| value.to_vec())
}

impl Entry {
    fn add_to(&self, to: &mut Vec<u8>) {
        add_u64s(to, &[self.term]);
        match &self.what {
            What::Start(by) => {
                to.push(0);
                add_u64s(to, &[*by]);
            }
            What::Put(key, value, until) => {
                to.push(1);
                add_block(to, key);
                add_block(to, value);
                add_option(to, *until);
            }
            What::Del(key) => {
                to.push(2);
                add_block(to, key);
            }
        }
    }

    fn take(from: &mut Bytes<'_>) -> Option<Entry> {
        let term = from.number()?;
        let what = match from.u8()? {
            0 => What::Start(from.u64()?),
            1 => What::Put(key(from)?, value(from)?, option(from)?),
            2 => What::Del(key(from)?),
            _ => return None,
        };
        Some(Entry { term, what })
    }
}

impl Sent {
    fn add_to(&self, to: &mut Vec<u8>) {
        match self {
            Sent::New(entry) => {
                to.push(0);
                entry.add_to(to);
            }
            Sent::Yours {
                term,
                number,
                op,
                until,
            } => {
                to.push(1);
                add_u64s(to, &[*term, *number]);
                to.extend_from_slice(&op.to_le_bytes());
                add_option(to, *until);
            }
        }
    }

    fn take(from: &mut Bytes<'_>) -> Option<Sent> {
        Some(match from.u8()? {
            0 => Sent::New(Entry::take(from)?),
            1 => Sent::Yours {
                term: from.number()?,
                number: from.u64()?,
                op: from.u32()?,
                until: option(from)?,
            },
            _ => return None,
        })
    }
}

impl Op {
    fn add_to(&self, to: &mut Vec<u8>) {
        match self {
            Op::Put(key, value, seconds) => {
                to.push(1);
                add_block(to, key);
                add_block(to, value);
                add_option(to, *seconds);
            }
            Op::Del(key) => {
                to.push(2);
                add_block(to, key);
            }
            Op::Get(key) => {
                to.push(3);
                add_block(to, key);
            }
            Op::Swap(key, old, new) => {
                to.push(4);
                [key, old, new].iter().for_each(|part| add_block(to, part));
            }
        }
    }

    fn take(from: &mut Bytes<'_>) -> Option<Op> {
        Some(match from.u8()? {
            1 => Op::Put(key(from)?, value(from)?, option(from)?),
            2 => Op::Del(key(from)?),
            3 => Op::Get(key(from)?),
            4 => Op::Swap(key(from)?, value(from)?, value(from)?),
            _ => return None,
        })
    }
}

impl Reply {
    fn add_to(&self, to: &mut Vec<u8>) {
        match self {
            Reply::Unknown => to.push(0),
            Reply::Refused => to.push(1),
            Reply::SettledAt(index) => {
                to.push(3);
                add_u64s(to, &[*index]);
            }
            Reply::Answers(answers) => {
                to.push(2);
                add_list(to, answers, |to, answer| match answer {
                    Answer::Ok(number) => {
                        to.push(0);
                        add_u64s(to, &[*number]);
                    }
                    Answer::Value(value) => {
                        to.push(1);
                        add_block(to, value);
                    }
                    Answer::Missing => to.push(2),
                    Answer::No => to.push(3),
                });
            }
        }
    }

    fn take(from: &mut Bytes<'_>) -> Option<Reply> {
        Some(match from.u8()? {
            0 => Reply::Unknown,
            1 => Reply::Refused,
            3 => Reply::SettledAt(from.number()?),
            2 => Reply::Answers(list(from, |from| {
                Some(match from.u8()? {
                    0 => Answer::Ok(from.u64()?),
                    1 => Answer::Value(value(from)?),
                    2 => Answer::Missing,
                    3 => Answer::No,
                    _ => return None,
                })
            })?),
            _ => return None,
        })
    }
}

/// In front of each message.
pub const FRAME: usize = 4 + 8;
/// No message is longer.
pub const MAX_MESSAGE: usize = 64 << 20;

/// The length of a message and its checksum.
pub fn frame(start: [u8; FRAME]) -> (usize, u64) {
    let mut start = Bytes(&start);
    let len = start.u32().unwrap() as usize;
    (len, start.u64().unwrap())
}

impl Message {
    /// With the length and the checksum in front.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut to = vec![0; FRAME];
        to.extend_from_slice(&[self.from as u8, self.sure as u8]);
        add_u64s(&mut to, &[self.id, self.group]);
        add_list(&mut to, &self.known, |to, id| add_u64s(to, &[*id]));
        let out = &mut to;
        match &self.body {
            Body::Hello => out.push(0),
            Body::Welcome { term, last } => {
                out.push(1);
                add_u64s(out, &[*term]);
                add_pos(out, *last);
            }
            Body::AskVote { trial, term, last } => {
                out.extend_from_slice(&[2, *trial as u8]);
                add_u64s(out, &[*term]);
                add_pos(out, *last);
            }
            Body::Vote { trial, term, yes } => {
                out.extend_from_slice(&[3, *trial as u8, *yes as u8]);
                add_u64s(out, &[*term]);
            }
            Body::Append {
                term,
                beat,
                before,
                settled,
                entries,
            } => {
                out.push(4);
                add_u64s(out, &[*term, *beat, *settled]);
                add_pos(out, *before);
                add_list(out, entries, |to, entry| entry.add_to(to));
            }
            Body::Appended {
                term,
                beat,
                yes,
                whole,
                index,
            } => {
                out.extend_from_slice(&[5, *yes as u8, *whole as u8]);
                add_u64s(out, &[*term, *beat, *index]);
            }
            Body::Beat {
                term,
                beat,
                settled,
                clock,
            } => {
                out.push(6);
                add_u64s(out, &[*term, *beat, *settled, *clock]);
            }
            Body::Beaten { term, beat, index } => {
                out.push(7);
                add_u64s(out, &[*term, *beat, *index]);
            }
            Body::Forward {
                term,
                number,
                until,
                ops,
            } => {
                out.push(8);
                add_u64s(out, &[*term, *number, *until]);
                add_list(out, ops, |to, op| op.add_to(to));
            }
            Body::Done { number, reply } => {
                out.push(9);
                add_u64s(out, &[*number]);
                reply.add_to(out);
            }
            Body::Lead { term } => {
                out.push(10);
                add_u64s(out, &[*term]);
            }
        }
        let len = (to.len() - FRAME) as u32;
        let check = crc::update(crc::START, &to[FRAME..]);
        to[..4].copy_from_slice(&len.to_le_bytes());
        to[4..FRAME].copy_from_slice(&check.to_le_bytes());
        to
    }

    /// Takes the bytes behind the frame. `None` if they are no message.
    pub fn from_bytes(bytes: &[u8], check: u64) -> Option<Message> {
        if crc::update(crc::START, bytes) != check {
            return None;
        }
        let mut from = Bytes(bytes);
        let (node, sure) = (from.u8()? as usize, from.flag()?);
        let (id, group) = (from.u64()?, from.u64()?);
        let known = list(&mut from, |from| from.u64())?;
        let body = match from.u8()? {
            0 => Body::Hello,
            1 => Body::Welcome {
                term: from.number()?,
                last: from.pos()?,
            },
            2 => Body::AskVote {
                trial: from.flag()?,
                term: from.number()?,
                last: from.pos()?,
            },
            3 => {
                let (trial, yes) = (from.flag()?, from.flag()?);
                let term = from.number()?;
                Body::Vote { trial, term, yes }
            }
            4 => Body::Append {
                term: from.number()?,
                beat: from.number()?,
                settled: from.number()?,
                before: from.pos()?,
                entries: list(&mut from, Sent::take)?,
            },
            5 => Body::Appended {
                yes: from.flag()?,
                whole: from.flag()?,
                term: from.number()?,
                beat: from.number()?,
                index: from.number()?,
            },
            6 => Body::Beat {
                term: from.number()?,
                beat: from.number()?,
                settled: from.number()?,
                clock: from.number()?,
            },
            7 => Body::Beaten {
                term: from.number()?,
                beat: from.number()?,
                index: from.number()?,
            },
            8 => Body::Forward {
                term: from.number()?,
                number: from.u64()?,
                until: from.number()?,
                ops: list(&mut from, Op::take)?,
            },
            9 => Body::Done {
                number: from.u64()?,
                reply: Reply::take(&mut from)?,
            },
            10 => Body::Lead {
                term: from.number()?,
            },
            _ => return None,
        };
        from.end()?;
        Some(Message {
            from: node,
            known,
            id,
            sure,
            group,
            body,
        })
    }
}
