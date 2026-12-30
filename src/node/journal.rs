//! What a node keeps on its disk: one file, to which it only ever adds.
//!
//! The file is built like the one of an ordinary store ([`format`](crate::format)), so a write that was
//! cut off and damage are told apart in the same way. Only the meaning is another one. The first
//! change of each group is a [`Header`]. It says what the node has promised to the others, and which
//! entries of the group's list the other changes are. If they begin at a number that the list had
//! already, the old entries from there on are gone.
//!
//! The first entry of each term is a mark that its leader sets. It changes nothing in the store.
//!
//! A `put` with a time says when its key ends, by the clock of the leader that took it. Nothing here looks at
//! a clock for that: the key is there until a `del` comes. (See [`member`](super::member).) A minikv from
//! before there was such a `put` says that a file with one is damaged, and leaves it alone.

use std::collections::{BTreeMap, VecDeque};
use std::ops::Bound;

use crate::error::{Doing, Error, Result};
use crate::folder::{DataFile, Folder};
use crate::format::{self, Change, GroupWriter, LogReader, Name, Place, State, Time};
use crate::log::Log;
use crate::node::message::Op;
use crate::store::{self, Kind};

pub const FILE: &str = "minikv.node";
const KIND: Kind = Kind {
    data: FILE,
    new_data: "minikv.node.new",
    format: NAME,
};
pub const NAME: &Name = b"minikv node 1\n\0\0";
const NOTE_TEXT: &[u8] =
    b"This folder belongs to a node of the program minikv. What it knows is in the file
minikv.node. This note is here so that minikv can tell if that file gets lost.
";
/// The key of a header.
const HEADER: &[u8] = b"header";

/// No number of an entry or a term gets near this.
pub const MAX_NUMBER: u64 = 1 << 60;

/// A place in the list. The order says which of two lists is the newer one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub term: u64,
    /// Counted from 1.
    pub index: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub term: u64,
    pub what: What,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum What {
    /// The first entry of a term, with the [`Who::id`] of its leader.
    Start(u64),
    /// With a time, the key has to end then.
    Put(Vec<u8>, Vec<u8>, Option<Time>),
    Del(Vec<u8>),
}

impl What {
    /// `None` for a `get`. For a `swap`, this is what it does if the old value is right. `until` is for a
    /// `put` with a time.
    pub fn of(op: Op, until: Option<Time>) -> Option<What> {
        match op {
            Op::Put(key, value, seconds) => Some(What::Put(key, value, seconds.and(until))),
            Op::Swap(key, _, value) => Some(What::Put(key, value, None)),
            Op::Del(key) => Some(What::Del(key)),
            Op::Get(_) => None,
        }
    }
}

impl What {
    /// Of the key that it changes.
    pub fn key(&self) -> Option<&[u8]> {
        match self {
            What::Start(_) => None,
            What::Put(key, ..) | What::Del(key) => Some(key),
        }
    }
}

impl Entry {
    pub fn bytes(&self) -> usize {
        16 + match &self.what {
            What::Start(_) => 8,
            What::Put(key, value, _) => key.len() + value.len(),
            What::Del(key) => key.len(),
        }
    }
}

/// Which node this is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Who {
    /// Its place in the list of nodes.
    pub me: usize,
    /// The list of nodes as the user wrote it.
    pub list: Vec<u8>,
    /// A random number, never 0, that was drawn when the folder was made. So the others notice when the
    /// node comes back with an empty folder.
    pub id: u64,
    /// The first `id` that this node heard of each node, 0 for none. Its own is there too.
    pub known: Vec<u64>,
    /// May it take part? Not before it is sure that it has forgotten nothing: see
    /// [`member`](super::member).
    pub sure: bool,
    /// It votes for nobody whose list ends before this.
    pub floor: Pos,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Vote {
    #[default]
    Free,
    For(usize),
    /// It may have voted in this term and doesn't remember.
    Forgotten,
}

/// What it promised.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Promise {
    pub term: u64,
    pub vote: Vote,
}

/// Entries of one term that follow each other.
#[derive(Clone, Copy, Debug)]
struct Run {
    term: u64,
    start: Option<u64>,
    changes: u64,
}

struct Header {
    /// Only when it changed.
    who: Option<Who>,
    promise: Promise,
    /// Up to here the list was settled.
    settled: u64,
    /// The number of the first entry in this group.
    first: u64,
    runs: Vec<Run>,
}

/// Takes bytes apart. `None` when there are too few of them, or wrong ones.
pub struct Bytes<'a>(pub &'a [u8]);

impl<'a> Bytes<'a> {
    pub fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(taken)
    }

    pub fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    pub fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    pub fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    /// The number of an entry or a term.
    pub fn number(&mut self) -> Option<u64> {
        self.u64().filter(|n| *n <= MAX_NUMBER)
    }

    pub fn flag(&mut self) -> Option<bool> {
        match self.u8()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    pub fn pos(&mut self) -> Option<Pos> {
        let (term, index) = (self.number()?, self.number()?);
        Some(Pos { term, index })
    }

    /// Bytes behind their length.
    pub fn block(&mut self) -> Option<&'a [u8]> {
        let len = self.u32()?;
        self.take(len as usize)
    }

    pub fn end(&self) -> Option<()> {
        self.0.is_empty().then_some(())
    }
}

pub fn add_u64s(to: &mut Vec<u8>, numbers: &[u64]) {
    for number in numbers {
        to.extend_from_slice(&number.to_le_bytes());
    }
}

pub fn add_block(to: &mut Vec<u8>, block: &[u8]) {
    to.extend_from_slice(&(block.len() as u32).to_le_bytes());
    to.extend_from_slice(block);
}

impl Header {
    fn to_bytes(&self) -> Vec<u8> {
        let mut to = Vec::new();
        to.push(match self.promise.vote {
            Vote::For(node) => node as u8,
            Vote::Free => 0xff,
            Vote::Forgotten => 0xfe,
        });
        add_u64s(&mut to, &[self.promise.term, self.settled, self.first]);
        to.extend_from_slice(&(self.runs.len() as u32).to_le_bytes());
        for run in &self.runs {
            to.push(run.start.is_some() as u8);
            add_u64s(
                &mut to,
                &[run.term, run.start.unwrap_or_default(), run.changes],
            );
        }
        if let Some(who) = &self.who {
            to.extend_from_slice(&[who.me as u8, who.known.len() as u8, who.sure as u8]);
            add_u64s(&mut to, &[who.id, who.floor.term, who.floor.index]);
            add_u64s(&mut to, &who.known);
            add_block(&mut to, &who.list);
        }
        to
    }

    fn from_bytes(bytes: &[u8]) -> Option<Header> {
        let mut from = Bytes(bytes);
        let vote = match from.u8()? {
            0xff => Vote::Free,
            0xfe => Vote::Forgotten,
            node => Vote::For(node as usize),
        };
        let (term, settled, first) = (from.number()?, from.number()?, from.number()?);
        let runs = (0..from.u32()?).map(|_| {
            let has_start = from.flag()?;
            let (term, start, changes) = (from.number()?, from.u64()?, from.number()?);
            Some(Run {
                term,
                start: has_start.then_some(start),
                changes,
            })
        });
        let runs = runs.collect::<Option<Vec<Run>>>()?;
        let who = match from.end() {
            Some(()) => None,
            None => {
                let (me, nodes) = (from.u8()? as usize, from.u8()? as usize);
                let (sure, id, floor) = (from.flag()?, from.u64()?, from.pos()?);
                let known: Option<Vec<u64>> = (0..nodes).map(|_| from.u64()).collect();
                let (known, list) = (known?, from.block()?.to_vec());
                from.end()?;
                Some(Who {
                    me,
                    list,
                    id,
                    known,
                    sure,
                    floor,
                })
            }
        };
        Some(Header {
            who,
            promise: Promise { term, vote },
            settled,
            first,
            runs,
        })
    }
}

/// Entries near this one can be found from here.
struct Signpost {
    index: u64,
    /// The state of the file in front of the group that begins with this entry.
    before: State,
}

/// Follows the changes of the file one after the other, whether they are read or were just written.
#[derive(Default)]
struct Memory {
    who: Option<Who>,
    promise: Promise,
    /// Up to here the list is settled, and what it says is in `places`.
    settled: u64,
    last: u64,
    /// The first entry of each term.
    starts: Vec<Pos>,
    /// What the leader wrote into the very first entry.
    first_start: u64,
    /// The entries behind `settled`. `None` changes nothing.
    waiting: VecDeque<Option<(Vec<u8>, Option<Place>)>>,
    places: BTreeMap<Vec<u8>, Place>,
    /// So many of them have to end.
    with_end: usize,
    signposts: Vec<Signpost>,
    /// What is still to come in this group, and how far it is settled then.
    runs: VecDeque<Run>,
    settled_then: u64,
    groups: u64,
    writes: u64,
}

/// Why something can't be in the file of a node.
type Wrong = &'static str;

impl Memory {
    fn change(&mut self, change: Change<'_>) -> std::result::Result<(), Wrong> {
        if self.runs.is_empty() {
            let header = change
                .value
                .filter(|_| change.key == HEADER && change.place.until.is_none())
                .and_then(Header::from_bytes)
                .ok_or("a group starts with something else than its header")?;
            let (end, check) = change.place.start();
            let before = State {
                groups: self.groups,
                writes: self.writes,
                end,
                check,
            };
            self.groups += 1;
            self.writes += 1;
            return self.header(header, before);
        }
        let place = change.value.is_some().then_some(change.place);
        self.entry(change.key.to_vec(), place);
        Ok(())
    }

    fn header(&mut self, header: Header, before: State) -> std::result::Result<(), Wrong> {
        if header.promise.term < self.promise.term || header.settled < self.settled {
            return Err("a number goes back");
        }
        self.promise = header.promise;
        match header.who {
            Some(who) => {
                let nodes = who.known.len();
                if who.me >= nodes || who.id == 0 || who.known[who.me] != who.id {
                    return Err("it doesn't say which node this is");
                }
                self.who = Some(who);
            }
            None if self.who.is_none() => return Err("it doesn't say which node this is"),
            None => {}
        }
        if !(self.settled + 1..=self.last + 1).contains(&header.first) {
            return Err("entries of the list are missing");
        }
        if !header.runs.is_empty() {
            let cut = header.first <= self.last;
            self.cut(header.first);
            let near = self.signposts.last().is_some_and(|post| {
                header.first < post.index + 64 && before.end < post.before.end + (256 << 10)
            });
            if cut || !near {
                self.signposts.push(Signpost {
                    index: header.first,
                    before,
                });
            }
        } else if header.first != self.last + 1 {
            return Err("entries of the list are missing");
        }
        let mut term = self.last_pos().term;
        let mut last = self.last;
        for run in &header.runs {
            let fits = match run.start {
                Some(_) => run.term > term,
                None => run.term == term && run.changes > 0,
            };
            if !fits || run.term > self.promise.term {
                return Err("the terms are in a wrong order");
            }
            term = run.term;
            last += run.start.iter().len() as u64 + run.changes;
            if last > MAX_NUMBER {
                return Err("a number is too big");
            }
        }
        if header.settled > last {
            return Err("more is settled than there is");
        }
        self.settled_then = header.settled;
        self.runs = header.runs.into();
        self.go_on();
        Ok(())
    }

    /// The entries from this one on are gone.
    fn cut(&mut self, first: u64) {
        self.last = first - 1;
        self.waiting.truncate((self.last - self.settled) as usize);
        self.starts.retain(|start| start.index < first);
        self.signposts.retain(|post| post.index < first);
    }

    fn entry(&mut self, key: Vec<u8>, place: Option<Place>) {
        self.writes += 1;
        self.last += 1;
        self.waiting.push_back(Some((key, place)));
        self.runs[0].changes -= 1;
        self.go_on();
    }

    /// Takes the marks at the start of a term, until a change has to come or the group ends.
    fn go_on(&mut self) {
        while let Some(run) = self.runs.front_mut() {
            if let Some(start) = run.start.take() {
                self.last += 1;
                self.starts.push(Pos {
                    term: run.term,
                    index: self.last,
                });
                self.waiting.push_back(None);
                if self.last == 1 {
                    self.first_start = start;
                }
            }
            if run.changes > 0 {
                return;
            }
            self.runs.pop_front();
        }
        self.settle(self.settled_then);
    }

    fn settle(&mut self, index: u64) {
        while self.settled < index {
            self.settled += 1;
            match self.waiting.pop_front().expect("checked by whoever calls") {
                None => {}
                Some((key, place)) => {
                    let has_end = |place: Option<Place>| place.is_some_and(|p| p.until.is_some());
                    self.with_end += has_end(place) as usize;
                    let old = match place {
                        Some(place) => self.places.insert(key, place),
                        None => self.places.remove(&key),
                    };
                    self.with_end -= has_end(old) as usize;
                }
            }
        }
    }

    fn writes_up_to(&self, index: u64) -> u64 {
        index - self.starts.partition_point(|start| start.index <= index) as u64
    }

    fn last_pos(&self) -> Pos {
        Pos {
            term: self.starts.last().map_or(0, |start| start.term),
            index: self.last,
        }
    }
}

/// The file of a node. After an error it must not be used any more.
pub struct Journal<F: Folder> {
    folder: F,
    log: Log<F::File>,
    memory: Memory,
    saved_settled: u64,
}

/// What a write to the journal changes. The rest stays as it is.
#[derive(Default)]
pub struct Update<'a> {
    pub who: Option<Who>,
    pub promise: Option<Promise>,
    /// These come behind the entry with the number in front of the first one.
    pub entries: Option<(u64, &'a [Entry])>,
}

/// An error about the file of a node says how a node is mended.
fn of_node(e: Error) -> Error {
    match e {
        Error::Damaged(what) => Error::DamagedNode(what),
        e => e,
    }
}

fn read<F: Folder>(file: &F::File) -> Result<(format::Checked, Memory)> {
    let mut memory = Memory::default();
    let mut wrong = None;
    let checked = format::check(file, NAME, &mut |change| {
        if wrong.is_none() {
            wrong = memory.change(change).err();
        }
    })
    .map_err(of_node)?;
    if !memory.runs.is_empty()
        || (memory.groups, memory.writes) != (checked.state.groups, checked.state.writes)
    {
        wrong = wrong.or(Some("the changes of a group don't fit its header"));
    }
    match wrong {
        Some(wrong) => Err(Error::DamagedNode(wrong.into())),
        None => Ok((checked, memory)),
    }
}

/// Where the value of each key is that is settled as far as this node knows, and the number of the last write
/// among them. For a node that is stopped.
pub fn settled_places<F: Folder>(file: &F::File) -> Result<(BTreeMap<Vec<u8>, Place>, u64)> {
    let memory = read::<F>(file)?.1;
    let writes = memory.writes_up_to(memory.settled);
    Ok((memory.places, writes))
}

pub fn value_at<F: Folder>(file: &F::File, key: &[u8], place: Place) -> Result<Vec<u8>> {
    format::value_at(file, key, place).map_err(of_node)
}

impl<F: Folder> Journal<F> {
    /// Checks the file of the node, or makes one with what `new` says. The caller has the folder's lock.
    pub fn open(folder: F, new: impl FnOnce() -> Who) -> Result<Self> {
        const OPENING: &str = "opening the folder of the node";
        if folder.exists(store::DATA).doing(OPENING)? {
            let what = "this folder holds an ordinary store, so it can't be the folder of a node";
            return Err(Error::Refused(what.into()));
        }
        let file = match folder.open(FILE, true).doing(OPENING)? {
            Some(file) => file,
            None if folder.exists(store::NOTE).doing(OPENING)? => {
                return Err(Error::DamagedNode("its data file is missing".into()));
            }
            None => {
                let header = Header {
                    who: Some(new()),
                    promise: Promise::default(),
                    settled: 0,
                    first: 1,
                    runs: Vec::new(),
                };
                let first = [(HEADER, &header.to_bytes()[..])];
                store::make_first_file(&folder, &KIND, NOTE_TEXT, &first)?
            }
        };
        let (checked, memory) = read::<F>(&file)?;
        if !folder.exists(store::NOTE).doing(OPENING)? {
            store::finish_making(&folder, NOTE_TEXT).doing("making the folder of the node")?;
        }
        // The others rely on what this node says it has. So what a stopped program left has to be safe
        // before anybody hears of it.
        let mut log = Log::new(file, checked);
        log.settle(&folder)
            .and_then(|()| log.file.sync())
            .doing(OPENING)?;
        Ok(Journal {
            folder,
            log,
            saved_settled: memory.settled,
            memory,
        })
    }

    /// Makes changes, all or none. They are safe when this returns.
    pub fn write(&mut self, update: Update<'_>) -> Result<()> {
        let memory = &self.memory;
        let (first, entries) = update.entries.unwrap_or((memory.last + 1, &[]));
        let mut runs: Vec<Run> = Vec::new();
        for entry in entries {
            let start = match entry.what {
                What::Start(by) => Some(by),
                _ => None,
            };
            if start.is_some() || runs.last().is_none_or(|run| run.term != entry.term) {
                runs.push(Run {
                    term: entry.term,
                    start,
                    changes: 0,
                });
            }
            runs.last_mut().unwrap().changes += start.is_none() as u64;
        }
        let header = Header {
            who: update.who,
            promise: update.promise.unwrap_or(memory.promise),
            settled: memory.settled,
            first,
            runs,
        };

        let before = self.log.state();
        let mut group = GroupWriter::new(before);
        group.change(HEADER, Some(&header.to_bytes()), None);
        let mut places = Vec::new();
        for entry in entries {
            let (key, value, until) = match &entry.what {
                What::Start(_) => continue,
                What::Put(key, value, until) => (key, Some(&value[..]), *until),
                What::Del(key) => (key, None, None),
            };
            let place = group.change(key, value, until);
            places.push((key, value.is_some().then_some(place)));
        }
        let writes = before.writes + 1 + places.len() as u64;
        group.end(before.groups + 1, writes);
        let after = group.state(before.groups + 1, writes);
        self.log.add(&group.bytes, after)?;

        self.saved_settled = header.settled;
        self.memory.groups += 1;
        self.memory.writes += 1;
        self.memory
            .header(header, before)
            .map_err(|wrong| Error::DamagedNode(wrong.into()))?;
        for (key, place) in places {
            self.memory.entry(key.clone(), place);
        }
        Ok(())
    }

    pub fn who(&self) -> &Who {
        self.memory.who.as_ref().expect("checked when it was read")
    }

    pub fn promise(&self) -> Promise {
        self.memory.promise
    }

    /// Where the list ends.
    pub fn last(&self) -> Pos {
        self.memory.last_pos()
    }

    /// The term of an entry. It is 0 in front of the first one, and `None` behind the last one.
    pub fn term_at(&self, index: u64) -> Option<u64> {
        if index > self.memory.last {
            return None;
        }
        let starts = &self.memory.starts;
        let i = starts.partition_point(|start| start.index <= index);
        Some(if i == 0 { 0 } else { starts[i - 1].term })
    }

    /// The first entry that has this term or a higher one.
    pub fn first_of(&self, term: u64) -> u64 {
        let starts = &self.memory.starts;
        let i = starts.partition_point(|start| start.term < term);
        starts
            .get(i)
            .map_or(self.memory.last + 1, |start| start.index)
    }

    /// How many entries up to this one are writes.
    pub fn writes_up_to(&self, index: u64) -> u64 {
        self.memory.writes_up_to(index)
    }

    pub fn settled(&self) -> u64 {
        self.memory.settled
    }

    /// The disk doesn't say yet how far the list is settled.
    pub fn settled_is_news(&self) -> bool {
        self.saved_settled < self.memory.settled
    }

    /// The entries up to this one count from now on. They have to be there.
    pub fn settle(&mut self, index: u64) {
        assert!(index <= self.memory.last);
        self.memory.settle(index);
    }

    /// A number that only this group has, once its first entry is settled.
    pub fn group(&self) -> u64 {
        match self.memory.settled {
            0 => 0,
            _ => self.memory.first_start,
        }
    }

    pub fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        let place = self.memory.places.get(key);
        place
            .map(|place| value_at::<F>(&self.log.file, key, *place))
            .transpose()
    }

    /// The keys of the entries that aren't settled yet, each with the number of its entry.
    pub fn unsettled_keys(&self) -> impl Iterator<Item = (u64, &[u8])> {
        let waiting = (self.memory.settled + 1..).zip(&self.memory.waiting);
        waiting.filter_map(|(index, change)| Some((index, &change.as_ref()?.0[..])))
    }

    /// Where the value of this key is. That is what the entry `index` says, if it isn't settled yet, or else
    /// what is settled.
    fn place(&self, key: &[u8], index: Option<u64>) -> Option<Place> {
        let memory = &self.memory;
        match index.and_then(|index| index.checked_sub(memory.settled + 1)) {
            Some(behind) => memory.waiting.get(behind as usize)?.as_ref()?.1,
            None => memory.places.get(key).copied(),
        }
    }

    /// When does this key have to end? `index` as for [`Journal::is_value`].
    pub fn until(&self, key: &[u8], index: Option<u64>) -> Option<Time> {
        self.place(key, index)?.until
    }

    /// Does one of the entries that aren't settled yet have an end?
    pub fn unsettled_has_end(&self) -> bool {
        let mut waiting = self.memory.waiting.iter().flatten();
        waiting.any(|(_, place)| place.is_some_and(|place| place.until.is_some()))
    }

    /// Looks at some of the settled keys, from this one on: those that have ended by now, and from where to go
    /// on the next time. Stops early when the ended ones have more bytes than `enough`.
    pub fn ended(
        &self,
        from: &[u8],
        look: usize,
        enough: usize,
        now: Time,
    ) -> (Vec<Vec<u8>>, Vec<u8>) {
        let (mut ended, mut bytes) = (Vec::new(), 0);
        if self.memory.with_end == 0 {
            return (ended, Vec::new());
        }
        let from = (Bound::Included(from), Bound::Unbounded);
        for (i, (key, place)) in self.memory.places.range::<[u8], _>(from).enumerate() {
            if i >= look || bytes > enough {
                return (ended, key.clone());
            }
            if place.has_ended(now) {
                bytes += key.len();
                ended.push(key.clone());
            }
        }
        (ended, Vec::new())
    }

    /// How many settled keys there are.
    pub fn keys(&self) -> usize {
        self.memory.places.len()
    }

    /// What the clock of this computer says.
    pub fn now(&self) -> Time {
        self.folder.now()
    }

    /// Does this key have this value? That is what the entry `index` says, if it isn't settled yet, or else
    /// what is settled.
    pub fn is_value(&self, key: &[u8], index: Option<u64>, value: &[u8]) -> Result<bool> {
        match self.place(key, index) {
            // Most values that are different don't even have the same length.
            Some(place) if place.fits(key, value) => {
                Ok(value_at::<F>(&self.log.file, key, place)? == value)
            }
            _ => Ok(false),
        }
    }

    /// The settled keys and values.
    pub fn pairs(&self) -> Result<BTreeMap<Vec<u8>, Vec<u8>>> {
        let places = self.memory.places.iter();
        places
            .map(|(key, place)| Ok((key.clone(), value_at::<F>(&self.log.file, key, *place)?)))
            .collect()
    }

    /// Entries from this one on: at least one if there is one, and not many more bytes than `enough`.
    pub fn entries(&self, from: u64, enough: usize) -> Result<Vec<Entry>> {
        let posts = &self.memory.signposts;
        let mut found = Vec::new();
        let (mut next, mut bytes) = (from, 0);
        while next <= self.memory.last && bytes < enough {
            // Behind the next signpost, this part of the file may tell of entries that are gone.
            let i = posts.partition_point(|post| post.index <= next) - 1;
            let until = posts
                .get(i + 1)
                .map_or(self.memory.last + 1, |post| post.index);
            let (mut state, end) = (posts[i].before, self.log.state().end);
            let mut reader = LogReader::new(&self.log.file, state.end, end);
            while next < until && bytes < enough {
                let mut parts = Parts::default();
                state = reader
                    .group(state, &mut |change| {
                        for (index, entry) in parts.change(change) {
                            if index == next && index < until && bytes < enough {
                                bytes += entry.bytes();
                                found.push(entry);
                                next += 1;
                            }
                        }
                    })
                    .map_err(of_node)?
                    .ok_or_else(|| of_node(format::damaged_at(state.end)))?;
            }
        }
        Ok(found)
    }
}

/// Takes one group apart that was checked before.
#[derive(Default)]
struct Parts {
    runs: VecDeque<Run>,
    next: u64,
}

impl Parts {
    fn change(&mut self, change: Change<'_>) -> Vec<(u64, Entry)> {
        let mut found = Vec::new();
        let mut add = |next: &mut u64, term, what| {
            found.push((*next, Entry { term, what }));
            *next += 1;
        };
        if self.runs.is_empty() {
            let Some(header) = change.value.and_then(Header::from_bytes) else {
                return found;
            };
            self.next = header.first;
            self.runs = header.runs.into();
        } else {
            let key = change.key.to_vec();
            let what = match change.value {
                Some(value) => What::Put(key, value.to_vec(), change.place.until),
                None => What::Del(key),
            };
            add(&mut self.next, self.runs[0].term, what);
            self.runs[0].changes -= 1;
        }
        while let Some(run) = self.runs.front_mut() {
            if let Some(start) = run.start.take() {
                add(&mut self.next, run.term, What::Start(start));
            }
            if run.changes > 0 {
                break;
            }
            self.runs.pop_front();
        }
        found
    }
}
