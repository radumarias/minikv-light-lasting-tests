//! What a node keeps on its disk, against a simple model of it, with every stop and failure.

use std::collections::BTreeMap;

use minikv::error::{Error, Result};
use minikv::node::journal::{Entry, Journal, Pos, Promise, Update, Vote, What, Who};

use crate::{Dice, Sim, Trouble};

#[derive(Clone, Debug)]
pub enum JournalAct {
    /// Entries, for some of the newest ones that aren't settled.
    Entries {
        instead_of: usize,
        new_term: bool,
        changes: Vec<(u8, Option<Vec<u8>>)>,
    },
    /// So many more are settled.
    Settle(usize),
    Vote(usize),
    /// It has heard of another node.
    Know(u8),
    Reopen,
    Trouble {
        after: usize,
        what: Trouble,
        part: usize,
        power: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    pub entries: Vec<Entry>,
    pub settled: u64,
    pub promise: Promise,
    pub who: Who,
}

impl Kept {
    fn new() -> Kept {
        Kept {
            entries: Vec::new(),
            settled: 0,
            promise: Promise::default(),
            who: Who {
                me: 1,
                list: b"a:1,b:1,c:1".into(),
                id: 7,
                known: vec![0, 7, 0],
                sure: true,
                floor: Pos::default(),
            },
        }
    }

    /// Everything that the journal can say has to be right.
    pub fn check(&self, journal: &Journal<Sim>) {
        assert_eq!(journal.who(), &self.who);
        assert_eq!(journal.promise(), self.promise);
        assert_eq!(journal.settled(), self.settled);
        let count = self.entries.len();
        let term = |index: usize| match index {
            0 => 0,
            _ => self.entries[index - 1].term,
        };
        let last = Pos {
            term: term(count),
            index: count as u64,
        };
        assert_eq!(journal.last(), last);
        assert_eq!(journal.term_at(count as u64 + 1), None);
        let mut writes = 0;
        for index in 0..=count {
            assert_eq!(journal.term_at(index as u64), Some(term(index)));
            if index > 0 {
                writes += !matches!(self.entries[index - 1].what, What::Start(_)) as u64;
            }
            assert_eq!(journal.writes_up_to(index as u64), writes);
            // From every place on: all of it, and only the next ones. In a long list, not every one.
            if count > 40 && index % 11 != count % 11 {
                continue;
            }
            let from = index as u64 + 1;
            assert_eq!(
                journal.entries(from, usize::MAX).unwrap(),
                self.entries[index..]
            );
            let some = journal.entries(from, 1).unwrap();
            assert!(!some.is_empty() || index == count);
            assert_eq!(some, self.entries[index..index + some.len()]);
        }
        for wanted in 1..=last.term + 1 {
            let first = self.entries.iter().position(|entry| entry.term >= wanted);
            let first = first.unwrap_or(count) as u64 + 1;
            assert_eq!(journal.first_of(wanted), first);
        }
        assert_eq!(journal.pairs().unwrap(), self.pairs());
        // What it says about ends, a few keys at a time.
        let ends = self.ends();
        for now in [0, 100, 255] {
            let (mut found, mut from) = (Vec::new(), Vec::new());
            for look in 1.. {
                let (ended, next) = journal.ended(&from, 1 + look % 3, look % 2, now);
                found.extend(ended);
                from = next;
                if from.is_empty() {
                    break;
                }
            }
            let ended = ends.iter().filter(|(_, until)| **until <= now);
            assert!(
                found.iter().eq(ended.map(|(key, _)| key)),
                "{found:?} at {now}"
            );
        }
        for key in self.pairs().keys() {
            assert_eq!(journal.until(key, None), ends.get(key).copied());
        }
        let group = match self.entries.first() {
            Some(Entry {
                what: What::Start(by),
                ..
            }) if self.settled > 0 => *by,
            _ => 0,
        };
        assert_eq!(journal.group(), group);
    }

    /// The settled keys that have an end.
    fn ends(&self) -> BTreeMap<Vec<u8>, u64> {
        let mut ends = BTreeMap::new();
        for entry in &self.entries[..self.settled as usize] {
            if let Some(key) = entry.what.key() {
                match entry.what {
                    What::Put(_, _, Some(until)) => drop(ends.insert(key.to_vec(), until)),
                    _ => drop(ends.remove(key)),
                }
            }
        }
        ends
    }

    pub fn pairs(&self) -> BTreeMap<Vec<u8>, Vec<u8>> {
        let mut pairs = BTreeMap::new();
        for entry in &self.entries[..self.settled as usize] {
            match &entry.what {
                What::Start(_) => {}
                What::Put(key, value, _) => drop(pairs.insert(key.clone(), value.clone())),
                What::Del(key) => drop(pairs.remove(key)),
            }
        }
        pairs
    }
}

fn open(sim: &Sim) -> Result<Journal<Sim>> {
    Journal::open(sim.clone(), || Kept::new().who)
}

/// Carries out all of it. After each stop, the last write is there whole or not at all, and everything
/// before it is. Hands over what is kept at the end.
pub fn run(sim: &Sim, acts: &[JournalAct], seed: u64) -> Kept {
    let mut dice = Dice::new(seed);
    let mut kept = Kept::new();
    // What the disk says of `settled` may be older.
    let mut saved = 0;
    let mut power_next = false;
    let mut journal = open(sim).unwrap();
    for (i, act) in acts.iter().enumerate() {
        let mut after = kept.clone();
        let done = match act {
            JournalAct::Entries {
                instead_of,
                new_term,
                changes,
            } => {
                let free = kept.entries.len() - kept.settled as usize;
                let stay = kept.entries.len() - instead_of.min(&free);
                after.entries.truncate(stay);
                let last_term = after.entries.last().map_or(0, |entry| entry.term);
                if *new_term || *instead_of > 0 || last_term == 0 {
                    after.promise.term += 1;
                    after.promise.vote = Vote::Free;
                    let what = What::Start(100 + i as u64);
                    let term = after.promise.term;
                    after.entries.push(Entry { term, what });
                }
                let term = after.entries.last().unwrap().term;
                after
                    .entries
                    .extend(changes.iter().map(|(key, value)| Entry {
                        term,
                        what: match value {
                            Some(value) => {
                                let until = (value.len() % 3 == 0).then_some(1 + *key as u64);
                                What::Put(vec![key % 4], value.clone(), until)
                            }
                            None => What::Del(vec![key % 4]),
                        },
                    }));
                if after.entries.len() == stay {
                    continue;
                }
                journal.write(Update {
                    promise: Some(after.promise),
                    entries: Some((stay as u64 + 1, &after.entries[stay..])),
                    who: None,
                })
            }
            JournalAct::Settle(more) => {
                let settled = (kept.settled + *more as u64).min(kept.entries.len() as u64);
                journal.settle(settled);
                kept.settled = settled;
                assert_eq!(journal.settled_is_news(), saved < settled);
                continue;
            }
            JournalAct::Vote(node) => {
                after.promise = Promise {
                    term: after.promise.term + 1,
                    vote: match node % 4 {
                        3 => Vote::Forgotten,
                        node => Vote::For(node),
                    },
                };
                journal.write(Update {
                    promise: Some(after.promise),
                    ..Update::default()
                })
            }
            JournalAct::Know(id) => {
                after.who.known[*id as usize % 2 * 2] = 1 + *id as u64;
                after.who.floor.index += 1;
                journal.write(Update {
                    who: Some(after.who.clone()),
                    ..Update::default()
                })
            }
            JournalAct::Reopen => {
                kept.settled = saved;
                drop(journal);
                journal = open(sim).unwrap_or_else(|e| {
                    assert!(sim.had_trouble(), "{e}");
                    match power_next {
                        true => sim.power_cut(&mut dice),
                        false => sim.restart(),
                    }
                    open(sim).unwrap()
                });
                kept.check(&journal);
                continue;
            }
            JournalAct::Trouble {
                after,
                what,
                part,
                power,
            } => {
                sim.trouble(*after, *what, *part);
                power_next = *power;
                continue;
            }
        };
        match done {
            Ok(()) => {
                assert!(
                    !sim.bytes_wait_in(minikv::node::journal::FILE),
                    "not all is safe"
                );
                saved = after.settled;
                kept = after;
                kept.check(&journal);
            }
            Err(Error::Io(..)) => {
                match power_next {
                    true => sim.power_cut(&mut dice),
                    false => sim.restart(),
                }
                journal = open(sim).unwrap();
                if journal.promise() == after.promise
                    && journal.who() == &after.who
                    && journal.last().index == after.entries.len() as u64
                {
                    kept = after;
                    saved = kept.settled;
                } else {
                    kept.settled = saved;
                }
                kept.check(&journal);
            }
            Err(e) => panic!("{e}"),
        }
    }
    drop(journal);
    sim.power_cut(&mut dice);
    kept.settled = saved;
    kept.check(&open(sim).unwrap());
    kept
}
