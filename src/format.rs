//! The bytes of the data file.
//!
//! ```text
//! 0      the name of the format, then zeros
//! 4096   slot 0: a State, then zeros
//! 8192   slot 1: a State, then zeros
//! 12288  the log: groups of changes, each closed by an End
//! ```
//!
//! A [`State`] says how far the log goes and what its checksum is there. Group number `c` is written
//! in two steps, each of them synced: first the group behind the end of the log, then its State into
//! slot `c % 2`. Only then does anybody hear `ok`. So the other slot always holds the group before,
//! and since the log says what each State was, every byte of both slots is known:
//!
//! * A group that no slot speaks of was cut off, and nobody heard `ok` for it.
//! * Everything up to the newest State was promised. If one byte of it is wrong, that is damage.
//!
//! The checksum runs on from the start of the log, through all changes, and is written behind each of
//! them. So a change that is missing, moved or from another file is noticed too.
//!
//! The first group of a file is what the file was made with: nothing, or what `compact` kept.
//!
//! A group holds only the last change of each key. Its End counts the others too, so the number of
//! writes can grow by more than there are changes in the group.
//!
//! Lines of `load` that are written together are a group too, but each of them is a write of its own,
//! with its own number. Such a change carries the mark [`OWN`], and the group has all of them, also those
//! that a later one replaces. So [`salvage`] can go back to each single one. A group without the mark is
//! there whole or not at all: a `batch`, or anything from before there was the mark.
//!
//! A `put` whose key ends by itself is an entry of its own kind, which says when that is. Files from
//! before there was such a kind, or the mark, are right files. A minikv from that time calls a file with
//! such an entry damaged, and leaves it alone.

use crate::crc;
use crate::error::{Doing, Error, Result};
use crate::folder::DataFile;

pub const MAX_KEY: usize = 1024;
pub const MAX_VALUE: usize = 1_000_000;

/// Stands at the start of a file, and says what the changes in it mean.
pub type Name = [u8; 16];
/// An ordinary store.
pub const NAME: &Name = b"minikv store 1\n\0";
/// Milliseconds since 1970.
pub type Time = u64;

pub const PAGE: u64 = 4096;
pub const LOG_START: u64 = 3 * PAGE;
pub const STATE_LEN: usize = 40;

const PUT: u8 = 1;
const DEL: u8 = 2;
const END: u8 = 3;
const PUT_UNTIL: u8 = 4;
/// Added to the kind of a change that is a write of its own, whatever else is in its group.
const OWN: u8 = 8;
const CHECK_LEN: usize = 8;
const END_LEN: usize = 1 + 8 + 8 + CHECK_LEN;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    /// How many groups the log has.
    pub groups: u64,
    /// The number of the last write.
    pub writes: u64,
    /// Where the log ends in the file.
    pub end: u64,
    /// The checksum of the whole log up to there.
    pub check: u64,
}

impl State {
    /// Before the first group.
    pub const EMPTY: State = State {
        groups: 0,
        writes: 0,
        end: LOG_START,
        check: crc::START,
    };

    pub fn to_bytes(self) -> [u8; STATE_LEN] {
        let mut bytes = [0; STATE_LEN];
        for (i, field) in [self.groups, self.writes, self.end, self.check]
            .into_iter()
            .enumerate()
        {
            bytes[i * 8..][..8].copy_from_slice(&field.to_le_bytes());
        }
        let check = crc::update(crc::START, &bytes[..32]);
        bytes[32..].copy_from_slice(&check.to_le_bytes());
        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<State> {
        let state = State {
            groups: u64_at(bytes, 0),
            writes: u64_at(bytes, 8),
            end: u64_at(bytes, 16),
            check: u64_at(bytes, 24),
        };
        (state.to_bytes() == bytes).then_some(state)
    }

    pub fn slot_at(self) -> u64 {
        slot_at(self.groups % 2)
    }
}

fn slot_at(slot: u64) -> u64 {
    PAGE * (1 + slot)
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

/// Everything in front of the log, for a new file. `before` is the state one group earlier.
pub fn head(name: &Name, before: State, state: State) -> Vec<u8> {
    let mut head = vec![0; LOG_START as usize];
    head[..name.len()].copy_from_slice(name);
    for state in [before, state] {
        head[state.slot_at() as usize..][..STATE_LEN].copy_from_slice(&state.to_bytes());
    }
    head
}

/// Turns changes into the bytes of a group.
pub struct GroupWriter {
    pub bytes: Vec<u8>,
    /// Each of the changes is a write of its own.
    pub own: bool,
    /// Where `bytes` go in the file.
    at: u64,
    check: u64,
}

impl GroupWriter {
    pub fn new(before: State) -> GroupWriter {
        GroupWriter {
            bytes: Vec::new(),
            own: false,
            at: before.end,
            check: before.check,
        }
    }

    /// The bytes so far, and where they go. The next ones go behind them.
    pub fn take(&mut self) -> (Vec<u8>, u64) {
        let at = self.at;
        self.at += self.bytes.len() as u64;
        (std::mem::take(&mut self.bytes), at)
    }

    /// No value takes the key away. With `until`, the key ends by itself at that time. Says where the
    /// change will be.
    pub fn change(&mut self, key: &[u8], value: Option<&[u8]>, until: Option<Time>) -> Place {
        assert!((1..=MAX_KEY).contains(&key.len()));
        let (from, check_before) = (self.bytes.len(), self.check);
        let kind = match (value, until) {
            (None, _) => DEL,
            (Some(_), None) => PUT,
            (Some(_), Some(_)) => PUT_UNTIL,
        };
        self.bytes.push(if self.own { kind | OWN } else { kind });
        self.bytes
            .extend_from_slice(&(key.len() as u16).to_le_bytes());
        if let Some(value) = value {
            assert!(value.len() <= MAX_VALUE);
            self.bytes
                .extend_from_slice(&(value.len() as u32).to_le_bytes());
            if let Some(until) = until {
                self.bytes.extend_from_slice(&until.to_le_bytes());
            }
        }
        self.bytes.extend_from_slice(key);
        self.bytes.extend_from_slice(value.unwrap_or_default());
        self.close(from);
        Place {
            until: until.filter(|_| value.is_some()),
            len: (self.bytes.len() - from) as u32,
            at: self.at + from as u64,
            check_before,
        }
    }

    pub fn end(&mut self, groups: u64, writes: u64) {
        let from = self.bytes.len();
        self.bytes.push(END);
        self.bytes.extend_from_slice(&groups.to_le_bytes());
        self.bytes.extend_from_slice(&writes.to_le_bytes());
        self.close(from);
    }

    fn close(&mut self, from: usize) {
        self.check = crc::update(self.check, &self.bytes[from..]);
        self.bytes.extend_from_slice(&self.check.to_le_bytes());
    }

    /// The state behind all of this. Call it after `end` with the same numbers.
    pub fn state(&self, groups: u64, writes: u64) -> State {
        State {
            groups,
            writes,
            end: self.at + self.bytes.len() as u64,
            check: self.check,
        }
    }
}

/// One change as it stands in the log.
#[derive(Clone, Copy, Debug)]
pub struct Change<'a> {
    pub key: &'a [u8],
    pub value: Option<&'a [u8]>,
    pub place: Place,
    /// Is it a write of its own, whatever else is in its group?
    own: bool,
}

/// Where a change is, and all it takes to check it once more by itself.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    /// From this time on the key is gone.
    pub until: Option<Time>,
    /// So many bytes of the file belong to it.
    pub len: u32,
    at: u64,
    check_before: u64,
}

impl Place {
    /// Where it starts in the file, and the checksum of everything in front of it.
    pub fn start(&self) -> (u64, u64) {
        (self.at, self.check_before)
    }

    /// Could it be this key with this value, going by its length?
    pub fn fits(&self, key: &[u8], value: &[u8]) -> bool {
        let until_len = if self.until.is_some() { 8 } else { 0 };
        self.len as usize == 1 + 2 + 4 + until_len + key.len() + value.len() + CHECK_LEN
    }

    pub fn has_ended(&self, now: Time) -> bool {
        self.until.is_some_and(|until| now >= until)
    }
}

enum Entry<'a> {
    Change(Change<'a>),
    End { groups: u64, writes: u64 },
}

/// How long is the entry that starts like this? `None` if none starts like this.
fn entry_len(start: &[u8]) -> Option<usize> {
    let key_len = || Some(u16::from_le_bytes(start.get(1..3)?.try_into().ok()?) as usize);
    let len = match kind_of(*start.first()?).0 {
        kind @ (PUT | PUT_UNTIL) => {
            let value_len = u32::from_le_bytes(start.get(3..7)?.try_into().ok()?) as usize;
            if value_len > MAX_VALUE {
                return None;
            }
            let until_len = if kind == PUT_UNTIL { 8 } else { 0 };
            1 + 2 + 4 + until_len + key_len()? + value_len + CHECK_LEN
        }
        DEL => 1 + 2 + key_len()? + CHECK_LEN,
        END if start[0] == END => return Some(END_LEN),
        _ => return None,
    };
    (1..=MAX_KEY).contains(&key_len()?).then_some(len)
}

/// The kind without the mark, and whether the mark is there.
fn kind_of(byte: u8) -> (u8, bool) {
    (byte & !OWN, byte & OWN != 0)
}

/// Checks the bytes of one whole entry, and takes it apart.
fn entry(bytes: &[u8], at: u64, check_before: u64) -> Option<(Entry<'_>, u64)> {
    let (body, stored) = bytes.split_at_checked(bytes.len().checked_sub(CHECK_LEN)?)?;
    let check = crc::update(check_before, body);
    if check.to_le_bytes() != stored || entry_len(body)? != bytes.len() {
        return None;
    }
    let (kind, own) = kind_of(body[0]);
    if kind == END {
        let (groups, writes) = (u64_at(body, 1), u64_at(body, 9));
        return Some((Entry::End { groups, writes }, check));
    }
    let key_len = u16::from_le_bytes([body[1], body[2]]) as usize;
    let (key_at, until) = match kind {
        PUT => (7, None),
        PUT_UNTIL => (15, Some(u64_at(body, 7))),
        _ => (3, None),
    };
    let (key, value) = body[key_at..].split_at(key_len);
    let change = Change {
        key,
        value: (kind != DEL).then_some(value),
        place: Place {
            until,
            at,
            len: bytes.len() as u32,
            check_before,
        },
        own,
    };
    Some((Entry::Change(change), check))
}

/// Reads the value of a `put` again, and checks it again.
pub fn value_at<F: DataFile>(file: &F, key: &[u8], place: Place) -> Result<Vec<u8>> {
    let mut bytes = vec![0; place.len as usize];
    let got = file
        .read_at(&mut bytes, place.at)
        .doing("reading the store")?;
    if got == bytes.len() {
        if let Some((Entry::Change(change), _)) = entry(&bytes, place.at, place.check_before) {
            if let (true, Some(value)) = (change.key == key, change.value) {
                return Ok(value.to_vec());
            }
        }
    }
    Err(damaged_at(place.at))
}

pub fn damaged_at(at: u64) -> Error {
    Error::Damaged(format!("wrong bytes at or behind byte {at} of the file"))
}

/// Reads the log in big steps.
pub struct LogReader<'f, F> {
    file: &'f F,
    /// Nothing behind this counts.
    end: u64,
    /// Where `buf[from]` is in the file.
    at: u64,
    buf: Vec<u8>,
    from: usize,
    to: usize,
    /// As far as the last group could be read, if each of its changes is a write of its own: what the
    /// state would be if the group ended there. `None` if not one of them could be read.
    own_writes: Option<State>,
}

impl<'f, F: DataFile> LogReader<'f, F> {
    pub fn new(file: &'f F, at: u64, end: u64) -> Self {
        LogReader {
            file,
            end,
            at,
            buf: vec![0; 256 * 1024],
            from: 0,
            to: 0,
            own_writes: None,
        }
    }

    /// The next bytes: `want` of them, or as many as there are.
    fn peek(&mut self, want: usize) -> Result<&[u8]> {
        if self.to - self.from < want {
            self.buf.copy_within(self.from..self.to, 0);
            self.to -= self.from;
            self.from = 0;
            if self.buf.len() < want {
                self.buf.resize(want, 0);
            }
            let next = self.at + self.to as u64;
            let room = (self.buf.len() - self.to) as u64;
            let step = room.min(self.end.saturating_sub(next)) as usize;
            self.to += self
                .file
                .read_at(&mut self.buf[self.to..][..step], next)
                .doing("reading the store")?;
        }
        Ok(&self.buf[self.from..self.to.min(self.from + want)])
    }

    /// Reads one group and hands its changes to `visit`. `None` if no whole, right group is there.
    pub fn group(
        &mut self,
        before: State,
        visit: &mut dyn FnMut(Change<'_>),
    ) -> Result<Option<State>> {
        let mut own_writes = None;
        let state = self.group_and_own(before, &mut own_writes, visit);
        self.own_writes = own_writes;
        state
    }

    fn group_and_own(
        &mut self,
        before: State,
        own_writes: &mut Option<State>,
        visit: &mut dyn FnMut(Change<'_>),
    ) -> Result<Option<State>> {
        let mut check = before.check;
        let mut changes = 0;
        loop {
            let Some(len) = entry_len(self.peek(7)?) else {
                return Ok(None);
            };
            let at = self.at;
            let bytes = self.peek(len)?;
            if bytes.len() < len {
                return Ok(None);
            }
            let Some((entry, check_after)) = entry(bytes, at, check) else {
                return Ok(None);
            };
            check = check_after;
            let end = match entry {
                Entry::Change(change) => {
                    // All of a group have the mark, or none.
                    if changes > 0 && change.own != own_writes.is_some() {
                        return Ok(None);
                    }
                    changes += 1;
                    if change.own {
                        let Some(writes) = before.writes.checked_add(changes) else {
                            return Ok(None);
                        };
                        *own_writes = Some(State {
                            groups: before.groups + 1,
                            writes,
                            end: at + len as u64,
                            check,
                        });
                    }
                    visit(change);
                    None
                }
                Entry::End { groups, writes } => Some((groups, writes)),
            };
            self.from += len;
            self.at += len as u64;
            if let Some((groups, writes)) = end {
                let least = before.writes.checked_add(changes);
                let fits = groups == before.groups + 1
                    && match own_writes {
                        Some(own) => writes == own.writes,
                        None => least.is_some_and(|least| writes >= least),
                    };
                return Ok(fits.then_some(State {
                    groups,
                    writes,
                    end: self.at,
                    check,
                }));
            }
        }
    }
}

/// What a store that checks out looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Checked {
    pub state: State,
    /// The state one group earlier, which the other slot holds.
    pub before: State,
    /// The last group is whole, but was stopped before its slot was written (or while it was).
    /// Before anything else is written, that has to be finished.
    pub unfinished: bool,
}

/// Reads and checks the whole file, and hands every change to `visit`, oldest first.
pub fn check<F: DataFile>(
    file: &F,
    name: &Name,
    visit: &mut dyn FnMut(Change<'_>),
) -> Result<Checked> {
    let mut head = vec![0; LOG_START as usize];
    let got = file.read_at(&mut head, 0).doing("reading the store")?;
    if head[..name.len()] != name[..] {
        return Err(Error::Damaged("the file doesn't start like a store".into()));
    }
    let slot = |i: u64| &head[slot_at(i) as usize..][..STATE_LEN];
    let slots = states_in(&head);
    let used = [0..name.len(), slot_range(0), slot_range(1)];
    let blank = |i: usize| head[i] == 0 || used.iter().any(|r| r.contains(&i));
    if got < head.len() || !(0..head.len()).all(blank) {
        return Err(Error::Damaged(
            "the first bytes of the file are wrong".into(),
        ));
    }

    let newest = slots
        .into_iter()
        .flatten()
        .max_by_key(|s| s.groups)
        .filter(|s| s.groups > 0)
        .ok_or_else(|| Error::Damaged("the file no longer says how far it goes".into()))?;

    let size = file.size().doing("reading the store")?;
    if size < newest.end {
        return Err(Error::Damaged(format!(
            "the file has {size} bytes, but {} were stored",
            newest.end
        )));
    }

    let mut log = LogReader::new(file, LOG_START, newest.end);
    let (mut before, mut state) = (State::EMPTY, State::EMPTY);
    while state.end < newest.end {
        before = state;
        state = log
            .group(before, visit)?
            .ok_or_else(|| damaged_at(before.end))?;
    }
    if state != newest {
        return Err(Error::Damaged("the file says two different things".into()));
    }

    // Is there one more group, whole, that was stopped before its slot was written (or safe)? What
    // comes behind it, if anything, is the start of a further one.
    let other = slot((newest.groups + 1) % 2);
    let mut tail = LogReader::new(file, newest.end, size);
    if let Some(next) = tail.group(state, &mut |_| {})? {
        if cut_off(other, &next.to_bytes(), &before.to_bytes()) {
            LogReader::new(file, newest.end, size)
                .group(state, visit)?
                .filter(|again| *again == next)
                .ok_or_else(|| damaged_at(newest.end))?;
            return Ok(Checked {
                state: next,
                before: state,
                unfinished: true,
            });
        }
    }
    if other != before.to_bytes() {
        return Err(Error::Damaged(
            "one of the two notes of how far it goes is wrong".into(),
        ));
    }
    Ok(Checked {
        state,
        before,
        unfinished: false,
    })
}

/// What the two slots say, as far as they are right.
fn states_in(head: &[u8]) -> [Option<State>; 2] {
    [0, 1].map(|i| {
        let bytes = &head[slot_range(i)];
        State::from_bytes(bytes).filter(|s| s.groups % 2 == i)
    })
}

fn slot_range(slot: u64) -> std::ops::Range<usize> {
    let at = slot_at(slot) as usize;
    at..at + STATE_LEN
}

/// Is `bytes` what stands there when `new` was being written over `old` and that was stopped?
fn cut_off(bytes: &[u8], new: &[u8], old: &[u8]) -> bool {
    let done = bytes.iter().zip(new).take_while(|(a, b)| a == b).count();
    bytes[done..] == old[done..]
}

/// What a damaged file can still give.
#[derive(Debug)]
pub struct Salvage {
    /// The writes in front of the damage. `None` if not even the start of the log is known for sure.
    pub good: Option<GoodPart>,
    /// The number of the last write that was promised, as far as the slots still say.
    pub promised: Promised,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Promised {
    Exactly(u64),
    /// One of the slots is damaged, and it may have been the newer one.
    AtLeast(u64),
    Unknown,
}

/// The right start of a log, and how to make a whole log of it.
#[derive(Debug)]
pub struct GoodPart {
    pub state: State,
    /// The state one group earlier.
    pub before: State,
    /// Not everything up to `state.end` stands in the file like that: these bytes go to these places.
    pub instead: Vec<(u64, Vec<u8>)>,
}

/// Reads a damaged file up to the first write that is damaged.
pub fn salvage<F: DataFile>(file: &F) -> Result<Salvage> {
    let mut head = vec![0; LOG_START as usize];
    file.read_at(&mut head, 0).doing("reading the store")?;
    let slots = states_in(&head);
    let last = slots.iter().flatten().map(|state| state.writes).max();
    let promised = match (last, slots) {
        (Some(last), [Some(_), Some(_)]) => Promised::Exactly(last),
        (Some(last), _) => Promised::AtLeast(last),
        (None, _) => Promised::Unknown,
    };
    let size = file.size().doing("reading the store")?;
    let good = good_part(file, size, slots)?;
    Ok(Salvage { good, promised })
}

fn good_part<F: DataFile>(
    file: &F,
    size: u64,
    slots: [Option<State>; 2],
) -> Result<Option<GoodPart>> {
    let mut log = LogReader::new(file, LOG_START, size);
    let mut instead = Vec::new();
    let mut before = State::EMPTY;
    // If the first group is damaged, what `compact` kept may be lost. But if there never was a `compact`,
    // that group has nothing in it, and always the same bytes. Then the next change can only be right
    // behind exactly these. Or a slot can tell: each group behind the first one raises the number of writes,
    // so if there are as many writes as such groups, the first group had number 0, and nothing in it.
    let first = log.group(before, &mut |_| {})?;
    let first_is_right = first.is_some();
    let mut state = first.unwrap_or_else(|| {
        let mut empty = GroupWriter::new(State::EMPTY);
        empty.end(1, 0);
        let state = empty.state(1, 0);
        instead.push((LOG_START, empty.bytes));
        state
    });
    let first = state;
    let mut log = LogReader::new(file, first.end, size);
    while let Some(next) = log.group(state, &mut |_| {})? {
        (before, state) = (state, next);
    }
    if let Some(own) = log.own_writes {
        // Some lines of a `load`. The group ends behind the last one that is right.
        let mut group = GroupWriter::new(own);
        group.end(own.groups, own.writes);
        (before, state) = (state, group.state(own.groups, own.writes));
        instead.push((own.end, group.bytes));
    }
    let sure = first_is_right || state != first || {
        let started_empty = |slot: &State| slot.groups.checked_sub(1) == Some(slot.writes);
        slots.iter().flatten().any(started_empty)
    };
    Ok(sure.then_some(GoodPart {
        state,
        before,
        instead,
    }))
}
