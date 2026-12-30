//! Any bytes as a message of another node, and any messages in any order: no panic, and a message that is
//! right reads back the same.
#![no_main]

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use minikv::crc;
use minikv::node::journal::{Entry, Pos, What};
use minikv::node::member::{Member, Out};
use minikv::node::message::{Answer, Body, Message, Op, Reply, Sent, FRAME};
use minikv_testkit::Sim;

#[derive(Arbitrary, Debug)]
enum Say {
    Hello,
    Welcome(u8, (u8, u8)),
    AskVote(bool, u8, (u8, u8)),
    Vote(bool, u8, bool),
    Append(u8, u8, (u8, u8), u8, Vec<(u8, u8)>),
    Appended(u8, u8, bool, u8),
    Beat(u8, u8, u8, u16),
    Beaten(u8, u8, u8),
    Forward(u8, u8, u16, Vec<u8>),
    Done(u8, Option<bool>, u8),
    Lead(u8),
    /// A client of this node.
    Ask(Vec<u8>),
    Wait(u16),
}

fn pos((term, index): (u8, u8)) -> Pos {
    let (term, index) = (term as u64, index as u64);
    Pos { term, index }
}

fn ops(kinds: Vec<u8>) -> Vec<Op> {
    let ops = kinds.into_iter().map(|kind| match kind % 4 {
        0 => Op::Del(vec![kind]),
        2 => Op::Put(vec![kind], vec![kind], (kind % 8 == 2).then_some(kind as u64)),
        1 => Op::Swap(vec![kind + 1], vec![kind + 1], vec![kind]),
        _ => Op::Get(vec![kind]),
    });
    ops.collect()
}

fuzz_target!(|data: (&[u8], Vec<(bool, [u8; 3], u8, bool, u8, Say)>)| {
    let (bytes, says) = data;
    if let Some(message) = Message::from_bytes(bytes, crc::update(crc::START, bytes)) {
        assert_eq!(&message.to_bytes()[FRAME..], bytes);
    }
    assert_eq!(Message::from_bytes(bytes, 0), None);

    let mut now = 1;
    let mut member = Member::open(Sim::default(), 0, "a:1,b:1,c:1", 1, now).unwrap();
    let mut first_number = 0u64;
    member.link(1, true);
    member.link(2, true);
    for (number, (second, known, id, sure, group, say)) in says.into_iter().enumerate() {
        let body = match say {
            Say::Hello => Body::Hello,
            Say::Welcome(term, last) => Body::Welcome {
                term: term as u64,
                last: pos(last),
            },
            Say::AskVote(trial, term, last) => Body::AskVote {
                trial,
                term: term as u64,
                last: pos(last),
            },
            Say::Vote(trial, term, yes) => Body::Vote {
                trial,
                term: term as u64,
                yes,
            },
            Say::Append(term, beat, before, settled, entries) => {
                // A list where each term starts with its mark, as every leader has it.
                let mut last = before.0;
                let entries = entries.into_iter().map(|(more, key)| {
                    let start = more % 4 == 0;
                    last = last.saturating_add(start as u8);
                    if more % 16 == 1 {
                        return Sent::Yours {
                            term: last as u64,
                            number: first_number.wrapping_add(key as u64 % 8),
                            op: more as u32 / 128,
                            until: (key % 2 == 0).then_some(key as u64),
                        };
                    }
                    Sent::New(Entry {
                        term: last as u64,
                        what: match start {
                            true => What::Start(key as u64),
                            false => What::Put(vec![key], vec![more], (more % 3 == 0).then_some(key as u64)),
                        },
                    })
                });
                Body::Append {
                    term: term as u64,
                    beat: beat as u64,
                    before: pos(before),
                    settled: settled as u64,
                    entries: entries.collect(),
                }
            }
            Say::Appended(term, beat, yes, index) => Body::Appended {
                term: term as u64,
                beat: beat as u64,
                yes,
                whole: index % 8 == 1,
                index: index as u64,
            },
            Say::Beat(term, beat, settled, clock) => Body::Beat {
                term: term as u64,
                beat: beat as u64,
                settled: settled as u64,
                clock: clock as u64,
            },
            Say::Beaten(term, beat, index) => Body::Beaten {
                term: term as u64,
                beat: beat as u64,
                index: index as u64,
            },
            Say::Forward(term, number, until, kinds) => Body::Forward {
                term: term as u64,
                number: number as u64,
                until: until as u64,
                ops: ops(kinds),
            },
            Say::Done(number, how, answers) => Body::Done {
                // The numbers start somewhere, so this one has to be found out.
                number: first_number.wrapping_add(number as u64 % 8),
                reply: match how {
                    None if answers % 2 == 1 => Reply::SettledAt(answers as u64 / 2),
                    None => Reply::Unknown,
                    Some(false) => Reply::Refused,
                    Some(true) => {
                        let mut all = vec![Answer::Missing; answers as usize];
                        all.iter_mut().step_by(3).for_each(|one| *one = Answer::No);
                        Reply::Answers(all)
                    }
                },
            },
            Say::Lead(term) => Body::Lead { term: term as u64 },
            Say::Ask(kinds) => {
                let gets = kinds.first().is_some_and(|kind| kind % 2 == 1);
                let mut ops = ops(kinds);
                ops.retain(|op| op.is_get() == gets);
                if !ops.is_empty() {
                    member.ask(number as u64, ops, now);
                }
                continue;
            }
            Say::Wait(time) => {
                now += time as u64 % 3000;
                let done = member.tick(now).and_then(|()| member.round(now));
                if done.and_then(|()| member.save(now)).is_err() {
                    return;
                }
                for out in member.take_out() {
                    if let Out::Send(_, message) = out {
                        if let (Body::Forward { number, .. }, 0) = (message.body, first_number) {
                            first_number = number;
                        }
                    }
                }
                continue;
            }
        };
        let message = Message {
            from: 1 + second as usize,
            known: known.map(|id| id as u64).to_vec(),
            id: id as u64,
            sure,
            group: group as u64 % 2,
            body,
        };
        let bytes = message.to_bytes();
        let (start, bytes) = bytes.split_first_chunk::<FRAME>().unwrap();
        let (len, check) = minikv::node::message::frame(*start);
        assert_eq!(len, bytes.len());
        assert_eq!(Message::from_bytes(bytes, check).as_ref(), Some(&message));
        // It may end with a message that something can't be, but not with a panic.
        if member
            .message(now, now.saturating_sub(id as u64), message)
            .is_err()
        {
            return;
        }
    }
});
