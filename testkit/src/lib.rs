//! For the tests and the fuzz targets: a folder in memory that can be stopped at any moment, with a
//! clock that can be set, and a simple model of what a store has to answer.

pub mod group;
pub mod journal;
pub mod repair;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::rc::Rc;

use minikv::error::{Error, Result};
use minikv::folder::{DataFile, Folder};
use minikv::format::Time;
use minikv::store::{self, Batch, Part, Writer};

/// Small random numbers from a seed, always the same ones.
pub struct Dice(u64);

impl Dice {
    pub fn new(seed: u64) -> Dice {
        Dice(seed)
    }

    pub fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % n.max(1) as u64) as usize
    }
}

#[derive(Clone)]
enum Op {
    Write(usize, Vec<u8>),
    Size(usize),
}

impl Op {
    fn apply(&self, bytes: &mut Vec<u8>) {
        match self {
            Op::Write(at, new) => {
                if bytes.len() < at + new.len() {
                    bytes.resize(at + new.len(), 0);
                }
                bytes[*at..at + new.len()].copy_from_slice(new);
            }
            Op::Size(size) => bytes.resize(*size, 0),
        }
    }
}

/// `seen` is what programs read, `safe` is what is left after the power fails.
#[derive(Clone, Default)]
struct Node {
    seen: Vec<u8>,
    safe: Vec<u8>,
    waiting: Vec<Op>,
}

#[derive(Clone)]
enum NameOp {
    Set(String, usize),
    /// The file itself moves, whatever else becomes safe.
    Rename(String, String, usize),
    Remove(String),
}

impl NameOp {
    fn apply(&self, names: &mut BTreeMap<String, usize>) {
        match self {
            NameOp::Set(name, node) => {
                names.insert(name.clone(), *node);
            }
            NameOp::Rename(from, to, node) => {
                if names.get(from) == Some(node) {
                    names.remove(from);
                }
                names.insert(to.clone(), *node);
            }
            NameOp::Remove(name) => {
                names.remove(name);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// The program is stopped: this step is done in part, and none after it.
    Stop,
    /// This step is done in part and fails. The next ones work.
    Fail,
    /// The disk is full from this step on: writes that need room fail.
    Full,
}

#[derive(Default)]
struct World {
    nodes: Vec<Node>,
    seen: BTreeMap<String, usize>,
    safe: BTreeMap<String, usize>,
    waiting: Vec<NameOp>,
    /// Steps that still work, then what happens, and how much of that step is still done.
    trouble: Option<(usize, Trouble, usize)>,
    stopped: bool,
    full: bool,
    /// Something went wrong since the last start.
    hit: bool,
    steps: usize,
    syncs: usize,
    clock: Time,
    small_file: u64,
    no_links: bool,
    /// Reading this byte of the data file fails.
    bad_place: Option<usize>,
}

enum Step {
    Do,
    Part(usize),
}

impl World {
    /// Counts one step that changes something.
    fn step(&mut self, needs_room: bool) -> io::Result<Step> {
        if self.stopped {
            return Err(io::Error::other("stopped"));
        }
        self.steps += 1;
        if let Some((left, trouble, part)) = &mut self.trouble {
            if *left > 0 {
                *left -= 1;
            } else {
                let (trouble, part) = (*trouble, *part);
                self.trouble = None;
                self.hit = true;
                match trouble {
                    Trouble::Stop => self.stopped = true,
                    Trouble::Fail => {}
                    Trouble::Full => self.full = true,
                }
                if trouble != Trouble::Full {
                    return Ok(Step::Part(part));
                }
            }
        }
        if self.full && needs_room {
            return Ok(Step::Part(7));
        }
        Ok(Step::Do)
    }

    fn change(&mut self, node: usize, op: Op) {
        op.apply(&mut self.nodes[node].seen);
        self.nodes[node].waiting.push(op);
    }

    fn change_name(&mut self, op: NameOp) -> io::Result<()> {
        if let Step::Part(_) = self.step(false)? {
            return Err(io::Error::other("trouble with a name"));
        }
        op.apply(&mut self.seen);
        self.waiting.push(op);
        Ok(())
    }
}

/// A folder in memory. Clones are the same folder.
#[derive(Clone)]
pub struct Sim(Rc<RefCell<World>>);

impl Default for Sim {
    fn default() -> Self {
        let sim = Sim(Default::default());
        sim.set_clock(1_000_000);
        sim.set_small_file(1_000_000);
        sim
    }
}

pub struct SimFile(Sim, usize);

impl std::fmt::Debug for Sim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (name, bytes) in self.all() {
            write!(f, "{name}: {} ", bytes.escape_ascii())?;
        }
        Ok(())
    }
}

impl Sim {
    pub fn trouble(&self, after: usize, what: Trouble, part: usize) {
        self.0.borrow_mut().trouble = Some((after, what, part));
    }

    /// The program is gone, a new one can start. What was written is still seen.
    pub fn restart(&self) {
        let mut w = self.0.borrow_mut();
        w.stopped = false;
        w.full = false;
        w.hit = false;
        w.trouble = None;
    }

    pub fn set_clock(&self, now: Time) {
        self.0.borrow_mut().clock = now;
    }

    /// From this size on, a file can be too big.
    pub fn set_small_file(&self, size: u64) {
        self.0.borrow_mut().small_file = size;
    }

    /// This disk can't give a file a second name.
    pub fn set_no_links(&self) {
        self.0.borrow_mut().no_links = true;
    }

    /// The disk can't read this byte of the data file any more.
    pub fn set_bad_place(&self, at: Option<usize>) {
        self.0.borrow_mut().bad_place = at;
    }

    pub fn had_trouble(&self) -> bool {
        self.0.borrow().hit
    }

    /// Another number means that the data file was replaced.
    pub fn data_file(&self) -> Option<usize> {
        self.0.borrow().seen.get(store::DATA).copied()
    }

    pub fn is_stopped(&self) -> bool {
        self.0.borrow().stopped
    }

    pub fn steps(&self) -> usize {
        self.0.borrow().steps
    }

    /// So often somebody waited for the disk.
    pub fn syncs(&self) -> usize {
        self.0.borrow().syncs
    }

    /// The power fails: of what wasn't synced, any sectors and any names may be there or not.
    pub fn power_cut(&self, dice: &mut Dice) {
        let mut w = self.0.borrow_mut();
        let keep_all = dice.below(4) == 0;
        for node in &mut w.nodes {
            for op in std::mem::take(&mut node.waiting) {
                match op {
                    Op::Size(_) => {
                        if keep_all || dice.below(2) == 0 {
                            op.apply(&mut node.safe);
                        }
                    }
                    Op::Write(at, bytes) => {
                        let mut from = 0;
                        while from < bytes.len() {
                            let to = bytes.len().min(from + 512 - (at + from) % 512);
                            if keep_all || dice.below(2) == 0 {
                                let part = bytes[from..to].to_vec();
                                Op::Write(at + from, part).apply(&mut node.safe);
                            }
                            from = to;
                        }
                    }
                }
            }
            node.seen = node.safe.clone();
        }
        let waiting = std::mem::take(&mut w.waiting);
        for op in waiting {
            if keep_all || dice.below(2) == 0 {
                op.apply(&mut w.safe);
            }
        }
        w.seen = w.safe.clone();
        drop(w);
        self.restart();
    }

    /// Would the data file be another one if the power failed now?
    pub fn name_waits(&self) -> bool {
        let w = self.0.borrow();
        w.seen.get(store::DATA) != w.safe.get(store::DATA)
    }

    /// Would the data file, or the one that is there after the power failed, miss any bytes?
    pub fn bytes_wait(&self) -> bool {
        self.bytes_wait_in(store::DATA)
    }

    /// The same for another file.
    pub fn bytes_wait_in(&self, name: &str) -> bool {
        let w = self.0.borrow();
        [&w.seen, &w.safe]
            .iter()
            .filter_map(|names| names.get(name))
            .any(|&n| !w.nodes[n].waiting.is_empty())
    }

    pub fn read(&self, name: &str) -> Option<Vec<u8>> {
        let w = self.0.borrow();
        w.seen.get(name).map(|&n| w.nodes[n].seen.clone())
    }

    /// Puts a file there from outside.
    pub fn put(&self, name: &str, bytes: Vec<u8>) {
        let mut w = self.0.borrow_mut();
        w.nodes.push(Node {
            seen: bytes.clone(),
            safe: bytes,
            waiting: Vec::new(),
        });
        let node = w.nodes.len() - 1;
        w.seen.insert(name.into(), node);
        w.safe.insert(name.into(), node);
    }

    pub fn delete(&self, name: &str) {
        let mut w = self.0.borrow_mut();
        w.seen.remove(name);
        w.safe.remove(name);
    }

    pub fn all(&self) -> BTreeMap<String, Vec<u8>> {
        let w = self.0.borrow();
        w.seen
            .iter()
            .map(|(name, &n)| (name.clone(), w.nodes[n].seen.clone()))
            .collect()
    }
}

impl Folder for Sim {
    type File = SimFile;

    fn lock(&self, _alone: bool) -> io::Result<()> {
        Ok(())
    }

    fn unlock(&self) -> io::Result<()> {
        Ok(())
    }

    fn open(&self, name: &str, _write: bool) -> io::Result<Option<SimFile>> {
        let w = self.0.borrow();
        Ok(w.seen.get(name).map(|&n| SimFile(self.clone(), n)))
    }

    fn exists(&self, name: &str) -> io::Result<bool> {
        Ok(self.0.borrow().seen.contains_key(name))
    }

    fn create(&self, name: &str, _like: Option<&SimFile>) -> io::Result<SimFile> {
        let mut w = self.0.borrow_mut();
        if let Some(&node) = w.seen.get(name) {
            if let Step::Part(_) = w.step(false)? {
                return Err(io::Error::other("trouble emptying a file"));
            }
            w.change(node, Op::Size(0));
            return Ok(SimFile(self.clone(), node));
        }
        w.nodes.push(Node::default());
        let node = w.nodes.len() - 1;
        w.change_name(NameOp::Set(name.into(), node))?;
        Ok(SimFile(self.clone(), node))
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let mut w = self.0.borrow_mut();
        let node = *w.seen.get(from).ok_or(io::ErrorKind::NotFound)?;
        w.change_name(NameOp::Rename(from.into(), to.into(), node))
    }

    fn link(&self, from: &str, to: &str) -> io::Result<()> {
        let mut w = self.0.borrow_mut();
        if w.seen.contains_key(to) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        if w.no_links {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let node = *w.seen.get(from).ok_or(io::ErrorKind::NotFound)?;
        w.change_name(NameOp::Set(to.into(), node))
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        self.0.borrow_mut().change_name(NameOp::Remove(name.into()))
    }

    fn is_current(&self, name: &str, file: &SimFile) -> io::Result<bool> {
        Ok(self.0.borrow().seen.get(name) == Some(&file.1))
    }

    fn sync(&self) -> io::Result<()> {
        let mut w = self.0.borrow_mut();
        w.syncs += 1;
        if let Step::Part(_) = w.step(false)? {
            return Err(io::Error::other("trouble syncing the folder"));
        }
        for op in std::mem::take(&mut w.waiting) {
            op.apply(&mut w.safe);
        }
        Ok(())
    }

    fn sync_parents(&self) -> io::Result<()> {
        Ok(())
    }

    fn share(&self, _file: &SimFile) -> io::Result<bool> {
        Ok(true)
    }

    fn unshare(&self, _file: &SimFile) -> io::Result<()> {
        Ok(())
    }

    fn now(&self) -> Time {
        self.0.borrow().clock
    }

    fn small_file(&self) -> u64 {
        self.0.borrow().small_file
    }

    fn same_access(&self, _old: &SimFile, _new: &SimFile) -> io::Result<bool> {
        Ok(true)
    }
}

impl DataFile for SimFile {
    fn size(&self) -> io::Result<u64> {
        Ok(self.0 .0.borrow().nodes[self.1].seen.len() as u64)
    }

    fn read_at(&self, buf: &mut [u8], at: u64) -> io::Result<usize> {
        let w = self.0 .0.borrow();
        let bytes = &w.nodes[self.1].seen;
        if w.seen.get(store::DATA) == Some(&self.1)
            && (w.bad_place)
                .is_some_and(|bad| (at as usize..at as usize + buf.len()).contains(&bad))
        {
            return Err(io::Error::from_raw_os_error(5));
        }
        let from = bytes.len().min(at as usize);
        let len = buf.len().min(bytes.len() - from);
        buf[..len].copy_from_slice(&bytes[from..from + len]);
        Ok(len)
    }

    fn write_at(&self, bytes: &[u8], at: u64) -> io::Result<()> {
        let mut w = self.0 .0.borrow_mut();
        let grows = w.nodes[self.1].seen.len() < at as usize + bytes.len();
        match w.step(grows)? {
            Step::Do => {
                w.change(self.1, Op::Write(at as usize, bytes.to_vec()));
                Ok(())
            }
            Step::Part(part) => {
                let part = part % (bytes.len() + 1);
                w.change(self.1, Op::Write(at as usize, bytes[..part].to_vec()));
                Err(io::ErrorKind::StorageFull.into())
            }
        }
    }

    fn set_size(&self, size: u64) -> io::Result<()> {
        let mut w = self.0 .0.borrow_mut();
        if let Step::Part(_) = w.step(false)? {
            return Err(io::Error::other("trouble setting the size"));
        }
        w.change(self.1, Op::Size(size as usize));
        Ok(())
    }

    /// After a failed sync, nobody writes the old changes any more, though they are still seen, and
    /// the next sync says that all is well. That is how Linux does it.
    fn sync(&self) -> io::Result<()> {
        let mut w = self.0 .0.borrow_mut();
        w.syncs += 1;
        let step = w.step(false)?;
        let stopped = w.stopped;
        let node = &mut w.nodes[self.1];
        let waiting = std::mem::take(&mut node.waiting);
        if let Step::Part(part) = step {
            if stopped || part % 2 == 1 {
                node.waiting = waiting;
            }
            return Err(io::Error::other("trouble syncing"));
        }
        for op in waiting {
            op.apply(&mut node.safe);
        }
        Ok(())
    }
}

type Pairs = BTreeMap<Vec<u8>, Vec<u8>>;

/// What was stored, and when it ends.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Model {
    pub writes: u64,
    pub pairs: BTreeMap<Vec<u8>, (Vec<u8>, Option<Time>)>,
}

/// What a store answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub writes: u64,
    pub pairs: Pairs,
    /// What it would answer if the clock were set back to 0. So this also shows what has ended and is
    /// still in the file.
    pub kept: Pairs,
}

impl Model {
    pub fn put(&mut self, key: &[u8], value: &[u8], until: Option<Time>) {
        self.writes += 1;
        self.pairs.insert(key.to_vec(), (value.to_vec(), until));
    }

    pub fn del(&mut self, key: &[u8]) {
        self.writes += 1;
        self.pairs.remove(key);
    }

    pub fn compact(&mut self, now: Time) {
        self.pairs
            .retain(|_, (_, until)| until.is_none_or(|until| now < until));
    }

    fn pairs_at(&self, now: Time) -> Pairs {
        let mut there = self.clone();
        there.compact(now);
        there.pairs.into_iter().map(|(k, (v, _))| (k, v)).collect()
    }

    /// What the store has to answer now.
    pub fn seen(&self, folder: &Sim) -> Seen {
        Seen {
            writes: self.writes,
            pairs: self.pairs_at(folder.now()),
            kept: self.pairs_at(0),
        }
    }

    /// After a change, the file has at most four times what is in the store, and a bit.
    fn check_size(&self, folder: &Sim) {
        let there = self
            .pairs
            .iter()
            .filter(|(_, (_, until))| until.is_none_or(|until| folder.now() < until));
        let bytes: usize = there
            .map(|(key, (value, until))| 15 + 8 * until.iter().len() + key.len() + value.len())
            .sum();
        let size = folder.read(store::DATA).unwrap().len() as u64;
        assert!(size <= folder.small_file() + 4 * bytes as u64, "too big");
    }

    /// Moves the clock to each moment at which a key ends, and just before it.
    pub fn check_all_ends(&self, folder: &Sim) {
        let now = folder.now();
        let ends: BTreeSet<Time> = self
            .pairs
            .values()
            .filter_map(|(_, until)| *until)
            .collect();
        for end in ends {
            for clock in [end - 1, end] {
                folder.set_clock(clock);
                assert_eq!(list(folder).unwrap(), self.pairs_at(clock), "at {clock}");
            }
        }
        folder.set_clock(now);
    }
}

/// The answers of `scan` and `get`. Fails if they disagree.
fn list(folder: &Sim) -> Result<Pairs> {
    let mut listed = Vec::new();
    if let Some(list) = store::list(folder)? {
        list.each(Part::ALL, &mut |key, value| {
            listed.push((key.to_vec(), value.to_vec()));
            Ok(())
        })?;
        // In parts it is the same list.
        for limit in [1, 2, 3, listed.len().max(1)] {
            let (mut parts, mut after) = (Vec::new(), None::<Vec<u8>>);
            loop {
                let part = Part {
                    after: after.as_deref(),
                    limit,
                };
                let before = parts.len();
                list.each(part, &mut |key, value| {
                    parts.push((key.to_vec(), value.to_vec()));
                    Ok(())
                })?;
                let new = parts.len() - before;
                assert_eq!(new, limit.min(listed.len() - before));
                if new == 0 {
                    break;
                }
                after = parts.last().map(|(key, _)| key.clone());
            }
            assert!(parts == listed, "{limit} at a time");
        }
        // `count` says the same, for some prefixes that are there and for some that aren't.
        for (key, _) in listed.iter().chain([&(vec![], vec![])]).take(20) {
            for len in [0, 1, 2, key.len()] {
                let start = &key[..len.min(key.len())];
                for prefix in [
                    start.to_vec(),
                    [start, b"\0"].concat(),
                    [start, b"\xff"].concat(),
                ] {
                    let there = listed.iter().filter(|(key, _)| key.starts_with(&prefix));
                    assert_eq!(list.count(&prefix), there.count(), "{prefix:?}");
                    let mut next = None;
                    let part = Part {
                        after: Some(&prefix),
                        limit: 1,
                    };
                    list.each(part, &mut |key, _| {
                        next = Some(key.to_vec());
                        Ok(())
                    })?;
                    let behind = listed.iter().map(|(key, _)| key).find(|key| **key > prefix);
                    assert_eq!(next.as_ref(), behind, "after {prefix:?}");
                }
            }
        }
    }
    assert!(listed.windows(2).all(|w| w[0].0 < w[1].0), "wrong order");
    for (key, value) in &listed {
        assert_eq!(store::get(folder, key)?.as_ref(), Some(value));
    }
    Ok(listed.into_iter().collect())
}

impl Seen {
    /// Everything the store in this folder answers. Fails if two ways to ask disagree.
    pub fn read(folder: &Sim) -> Result<Seen> {
        let now = folder.now();
        let pairs = list(folder)?;
        folder.set_clock(0);
        let kept = list(folder);
        folder.set_clock(now);
        let kept = kept?;
        for key in kept.keys().filter(|key| !pairs.contains_key(*key)) {
            assert_eq!(store::get(folder, key)?, None, "it has ended");
        }
        let writes = match folder.exists(store::DATA) {
            Ok(true) => Writer::open(folder)?.writes(),
            _ => 0,
        };
        Ok(Seen {
            writes,
            pairs,
            kept,
        })
    }
}

/// What to do with a key.
#[derive(Clone, Debug)]
pub enum To {
    Put(Vec<u8>),
    /// It ends after so many seconds.
    PutFor(Vec<u8>, u64),
    Del,
}

/// One thing to do with a store.
#[derive(Clone, Debug)]
pub enum Act {
    /// Changes that are written together.
    Write(Vec<(Vec<u8>, To)>),
    /// The same as lines of `load`: written together, but each of them counts for itself.
    Lines(Vec<(Vec<u8>, To)>),
    /// Another program puts the new value in place of the old one, if that is the value now. Without an old
    /// one, it takes what was stored last, also if that has ended.
    If {
        key: Vec<u8>,
        old: Option<Vec<u8>>,
        new: Vec<u8>,
    },
    Compact,
    /// Time goes by, or somebody sets the clock, back too: so many milliseconds.
    Clock(i64),
    /// The writer goes and a new one comes.
    Reopen,
    /// From now on another program writes. This one stays open and waits, as `load` does.
    Swap,
    /// Something happens after so many steps on the disk. Then the power fails, or not.
    Trouble {
        after: usize,
        what: Trouble,
        part: usize,
        power: bool,
    },
}

/// The changes for the store, which are carried out in the model at the same time.
pub fn batch_of(sim: &Sim, changes: &[(Vec<u8>, To)], model: &mut Model) -> Batch {
    fill(Batch::default(), sim, changes, model)
}

/// The same for lines of `load`.
pub fn lines_of(sim: &Sim, changes: &[(Vec<u8>, To)], model: &mut Model) -> Batch {
    fill(Batch::of_lines(), sim, changes, model)
}

fn fill(mut batch: Batch, sim: &Sim, changes: &[(Vec<u8>, To)], model: &mut Model) -> Batch {
    for (key, to) in changes {
        match to {
            To::Put(value) => {
                batch.put(key, value, None);
                model.put(key, value, None);
            }
            To::PutFor(value, seconds) => {
                batch.put(key, value, Some(*seconds));
                model.put(key, value, Some(sim.now() + seconds * 1000));
            }
            To::Del => {
                batch.del(key);
                model.del(key);
            }
        }
    }
    batch
}

/// Carries out all of it, with every stop and failure, and checks after each of them that what was
/// promised is there, and nothing half. Leaves a store in peace and returns what is in it.
pub fn run(sim: &Sim, acts: &[Act], seed: u64) -> Model {
    let mut dice = Dice::new(seed);
    let mut model = Model::default();
    let mut writer: Option<Writer<'_, Sim>> = None;
    let mut waiting: Option<Writer<'_, Sim>> = None;
    let mut power_next = false;
    // A new file is there, but its name isn't safe yet. If the power fails, the old file is back, and
    // with it what had ended. Until the next change.
    let mut older: Option<Model> = None;
    for act in acts {
        let mut after = model.clone();
        // The store was made small after a change, without being told.
        let mut by_itself = false;
        let done: Result<()> = match act {
            Act::Reopen => {
                writer = None;
                Ok(())
            }
            Act::Swap => {
                std::mem::swap(&mut writer, &mut waiting);
                Ok(())
            }
            Act::Clock(ms) => {
                sim.set_clock(sim.now().saturating_add_signed(*ms).max(1));
                Ok(())
            }
            Act::Trouble {
                after,
                what,
                part,
                power,
            } => {
                sim.trouble(*after, *what, *part);
                power_next = *power;
                Ok(())
            }
            Act::Write(changes) | Act::Lines(changes) => {
                let batch = match act {
                    Act::Lines(_) => lines_of(sim, changes, &mut after),
                    _ => batch_of(sim, changes, &mut after),
                };
                opened(sim, &mut writer).and_then(|w| {
                    let file = sim.data_file();
                    w.write(&batch)?;
                    by_itself = sim.data_file() != file;
                    Ok(())
                })
            }
            Act::If { key, old, new } => {
                let last = || after.pairs.get(key).map(|(value, _)| value.clone());
                let old = &old.clone().or_else(last).unwrap_or_default();
                let is_old = after.pairs_at(sim.now()).get(key) == Some(old);
                if is_old {
                    after.put(key, new, None);
                }
                let (file, number) = (sim.data_file(), is_old.then_some(after.writes));
                store::swap(sim, key, old, new).map(|done| {
                    assert_eq!(done, number, "swap {old:?}");
                    by_itself = sim.data_file() != file;
                })
            }
            Act::Compact => {
                after.compact(sim.now());
                opened(sim, &mut writer).and_then(|w| w.compact())
            }
        };
        let failed = match done {
            Ok(()) => {
                if matches!(act, Act::If { .. }) && after.writes == model.writes {
                    // What it relied on is safe, and nothing was changed.
                    assert!(!sim.bytes_wait() && !by_itself);
                    assert_eq!(after, model);
                } else if !matches!(
                    act,
                    Act::Clock(_) | Act::Reopen | Act::Swap | Act::Trouble { .. }
                ) {
                    assert!(!sim.bytes_wait(), "it says ok, but not all is safe");
                    assert!(by_itself || !sim.name_waits(), "the name isn't safe");
                    older = None;
                    if by_itself {
                        older = sim.name_waits().then(|| after.clone());
                        after.compact(sim.now());
                    }
                    if !matches!(act, Act::If { .. }) {
                        assert_eq!(writer.as_ref().unwrap().writes(), after.writes);
                    }
                    let nothing = matches!(act, Act::Write(changes) | Act::Lines(changes) if changes.is_empty());
                    if !nothing && !sim.had_trouble() {
                        after.check_size(sim);
                    }
                }
                model = after;
                // Then it was making the store small, and the change is safe already.
                sim.is_stopped()
            }
            Err(Error::Damaged(what)) => panic!("nothing was damaged, but it says: {what}"),
            Err(_) => {
                // Either the change is there whole, or not at all.
                if power_next {
                    waiting = None;
                }
                restart(sim, power_next, &mut dice);
                let there = Seen::read(sim).expect("the store works after a stop");
                if there == after.seen(sim) {
                    if matches!(act, Act::Compact) && older.is_none() {
                        older = Some(model);
                    }
                    model = after;
                } else {
                    let promised = format!("{model:?}, was doing {after:?}");
                    is_one_of(&there, &mut model, &mut older, sim, &promised);
                }
                true
            }
        };
        if !failed {
            continue;
        }
        writer = None;
        if sim.is_stopped() {
            if power_next {
                waiting = None;
            }
            restart(sim, power_next, &mut dice);
            let there = Seen::read(sim).expect("the store works after a stop");
            is_one_of(
                &there,
                &mut model,
                &mut older,
                sim,
                "stopped after the change",
            );
        }
        if dice.below(2) == 0 {
            // The next programs go on with what the stopped one left, and the power stays.
            continue;
        }
        // What was shown once stays, also if the power fails now.
        waiting = None;
        sim.power_cut(&mut dice);
        let now = Seen::read(sim).expect("the store still works");
        is_one_of(
            &now,
            &mut model,
            &mut older,
            sim,
            "shown before the power failed",
        );
    }
    drop((writer, waiting));
    sim.power_cut(&mut dice);
    let there = Seen::read(sim).expect("the store works at the end");
    is_one_of(&there, &mut model, &mut older, sim, "the end");
    model.check_all_ends(sim);
    model
}

/// Is `there` what `model` says, or else what `older` says? Then that is the model from now on.
fn is_one_of(there: &Seen, model: &mut Model, older: &mut Option<Model>, sim: &Sim, what: &str) {
    if *there == model.seen(sim) {
        return;
    }
    match older.take() {
        Some(older) if *there == older.seen(sim) => *model = older,
        older => panic!("{what}: there is {there:?}, not {model:?} or {older:?}"),
    }
}

fn restart(sim: &Sim, power: bool, dice: &mut Dice) {
    if power {
        sim.power_cut(dice);
    } else {
        sim.restart();
    }
}

fn opened<'s, 'w>(
    sim: &'s Sim,
    writer: &'w mut Option<Writer<'s, Sim>>,
) -> Result<&'w mut Writer<'s, Sim>> {
    if writer.is_none() {
        *writer = Some(Writer::open(sim)?);
    }
    let writer = writer.as_mut().unwrap();
    writer.refresh()?;
    Ok(writer)
}
