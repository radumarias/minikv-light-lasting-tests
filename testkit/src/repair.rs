//! What `repair` has to bring back: a store that remembers every moment, and checks for the tests and the
//! fuzz targets.

use minikv::error::Error;
use minikv::folder::Folder;
use minikv::format::{self, State, LOG_START, NAME, STATE_LEN};
use minikv::repair::{repair, Repaired};
use minikv::store::{self, Writer, DATA, NEW_DATA, REPAIRED};

use crate::{batch_of, lines_of, Model, Seen, Sim, To};

/// The first group of a store that never saw a `compact`.
const EMPTY_GROUP: usize = 25;

/// The store right after a write, and where that write ends in the data file.
#[derive(Clone, Debug)]
pub struct Moment {
    pub end: usize,
    pub model: Model,
}

/// A store in memory, with every moment that its data file still holds.
pub struct History {
    pub sim: Sim,
    pub moments: Vec<Moment>,
}

fn entry_len(key: &[u8], to: &To) -> usize {
    match to {
        To::Put(value) => 15 + key.len() + value.len(),
        To::PutFor(value, _) => 23 + key.len() + value.len(),
        To::Del => 11 + key.len(),
    }
}

impl Default for History {
    fn default() -> Self {
        let sim = Sim::default();
        Writer::open(&sim).unwrap();
        let mut history = History {
            sim,
            moments: Vec::new(),
        };
        history.start_anew(Model::default());
        history
    }
}

impl History {
    pub fn model(&self) -> Model {
        self.moments.last().unwrap().model.clone()
    }

    pub fn data(&self) -> Vec<u8> {
        self.sim.read(DATA).unwrap()
    }

    /// The file is a new one, with only this in it.
    fn start_anew(&mut self, model: Model) {
        let end = self.data().len();
        self.moments = vec![Moment { end, model }];
    }

    /// Changes that are written together: as a `batch`, or as lines of `load`.
    pub fn write(&mut self, changes: &[(Vec<u8>, To)], as_lines: bool) {
        if changes.is_empty() {
            return;
        }
        let (mut model, file) = (self.model(), self.sim.data_file());
        let mut writer = Writer::open(&self.sim).unwrap();
        // Behind that there can be something that was cut off.
        let mut end = writer.size() as usize;
        if as_lines && changes.len() > 1 {
            writer
                .write(&lines_of(&self.sim, changes, &mut model))
                .unwrap();
            let mut model = self.model();
            for change in changes {
                batch_of(&self.sim, std::slice::from_ref(change), &mut model);
                end += entry_len(&change.0, &change.1);
                let model = model.clone();
                self.moments.push(Moment { end, model });
            }
        } else {
            writer
                .write(&batch_of(&self.sim, changes, &mut model))
                .unwrap();
            end = writer.size() as usize;
            self.moments.push(Moment { end, model });
        }
        if self.sim.data_file() != file {
            // It made itself small.
            let mut model = self.model();
            model.compact(self.sim.now());
            self.start_anew(model);
        }
    }

    pub fn compact(&mut self) {
        let mut model = self.model();
        model.compact(self.sim.now());
        Writer::open(&self.sim).unwrap().compact().unwrap();
        self.start_anew(model);
    }

    /// The last moment in front of the first byte of the log that isn't as it was. `None` if `repair` has
    /// to give up.
    pub fn expected(&self, good: &[u8], bad: &[u8]) -> Option<&Moment> {
        let same_from = |from: usize| {
            let same = (good.iter().zip(bad).skip(from)).take_while(|(a, b)| a == b);
            from + same.count()
        };
        let start = LOG_START as usize;
        if bad.len() < start {
            // Too short for any log. But a slot can still say that nothing was in the first group.
            return self
                .moments
                .first()
                .filter(|_| self.a_slot_knows(good, bad));
        }
        let same = same_from(start);
        if let Some(moment) = self.moments.iter().rfind(|moment| moment.end <= same) {
            return Some(moment);
        }
        // The first group is damaged. If there was no compact, everyone knows what was in it.
        let first = &self.moments[0];
        if !self.never_compacted(good) {
            return None;
        }
        let same = same_from(start + EMPTY_GROUP);
        let last = self.moments.iter().rfind(|moment| moment.end <= same);
        last.filter(|moment| moment.model.writes > 0)
            .or(self.a_slot_knows(good, bad).then_some(first))
    }

    fn never_compacted(&self, good: &[u8]) -> bool {
        let first = &self.moments[0];
        first.model.writes == 0 && first.end == LOG_START as usize + EMPTY_GROUP && {
            let group = &good[LOG_START as usize..first.end];
            group[1..17] == [1u64.to_le_bytes(), 0u64.to_le_bytes()].concat()
        }
    }

    /// Does one of the slots still speak of the empty first group?
    fn a_slot_knows(&self, good: &[u8], bad: &[u8]) -> bool {
        self.never_compacted(good)
            && [1, 2].iter().any(|page| {
                let slot = bad.get(page * 4096..page * 4096 + STATE_LEN);
                slot.and_then(State::from_bytes).is_some_and(|state| {
                    let end = self.moments[0].end as u64;
                    (state.groups, state.writes, state.end) == (1, 0, end)
                })
            })
    }

    /// Puts these bytes in place of the data file and lets `repair` work on them. Checks everything that
    /// the user was promised, and goes on with the store as it is then. `false` if nothing could be done.
    pub fn damage_and_repair(&mut self, bad: Vec<u8>) -> bool {
        let good = self.data();
        self.sim.put(DATA, bad.clone());
        let before = self.sim.all();
        let file = self.sim.open(DATA, false).unwrap().unwrap();
        let is_damaged = match format::check(&file, NAME, &mut |_| {}) {
            Ok(_) => false,
            Err(Error::Damaged(_)) => true,
            Err(e) => panic!("{e}"),
        };
        let done = repair(&self.sim);
        if !is_damaged {
            let done = done.unwrap();
            assert!(done.message.is_none());
            assert!(self.sim.all() == before, "a store that is fine was changed");
            assert_eq!(done.writes, self.model().writes);
            return true;
        }
        let Some(moment) = self.expected(&good, &bad).cloned() else {
            assert!(matches!(done, Err(Error::Refused(_))), "too much");
            assert!(self.sim.all() == before, "something was changed");
            return false;
        };
        let done = done.expect("there is something to bring back");
        self.check(&done, &moment, &bad);
        self.moments
            .retain(|m| m.model.writes <= moment.model.writes);
        true
    }

    fn check(&self, done: &Repaired, moment: &Moment, bad: &[u8]) {
        assert_eq!(done.writes, moment.model.writes);
        let message = done.message.as_ref().expect("it says what it did");
        let files = self.sim.all();
        let name = message.rsplit(' ').next().unwrap();
        assert!(files[name] == bad, "the damaged file is not {name}");
        assert_eq!(
            Seen::read(&self.sim).unwrap(),
            moment.model.seen(&self.sim),
            "not the store right after write {}",
            done.writes
        );
        moment.model.check_all_ends(&self.sim);
        assert!(!self.sim.bytes_wait() && !self.sim.name_waits());
        let again = repair(&self.sim).unwrap();
        assert!(again.message.is_none() && again.writes == done.writes);
        assert!(self.sim.all() == files);
    }
}

/// After a stop or a failure: is every file still there that was there before, under whatever name? What
/// `repair` and `compact` leave half done doesn't count.
pub fn nothing_is_lost(sim: &Sim, before: &std::collections::BTreeMap<String, Vec<u8>>) {
    let files = sim.all();
    for (name, bytes) in before {
        if name == store::NOTE || name == REPAIRED {
            continue;
        }
        let there = files.iter().any(|(now, b)| {
            b == bytes && (now == name || now.starts_with(&format!("{name}.damaged-")))
        });
        assert!(there, "{name} is gone; there is {:?}", files.keys());
        assert!(name != NEW_DATA || !files.contains_key(NEW_DATA) || files[NEW_DATA] == *bytes);
    }
}
