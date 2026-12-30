//! What is written when, so that an `ok` holds, and what is read.
//!
//! Whoever calls this holds the folder's lock. Only a [`Listing`] needs none: nobody may print while
//! holding the lock, because whoever reads the output may be waiting for the same lock.
//!
//! A key that ends by itself stays in the file until `compact`, and is left out of every answer. The
//! clock is asked as late as possible: waiting for the lock and checking the file can take a while.
//! The newest change of a key counts also when it has ended, so an older value never comes back.
//!
//! After a change, a [`Writer`] looks whether the file has got too big, and then does by itself what
//! `compact` does. The change is safe by then, in the old file and in the new one. So nothing that
//! goes wrong there matters to it.

use std::collections::{BTreeMap, HashMap};
use std::ops::Bound;

use crate::crc;
use crate::error::{Doing, Error, Result};
use crate::folder::{DataFile, Folder};
use crate::format::{
    self, Change, Checked, GroupWriter, Name, Place, State, Time, NAME, STATE_LEN,
};
use crate::log::Log;
use crate::node::journal;

/// Everything that was stored.
pub const DATA: &str = "minikv.data";
/// The next data file while `compact` writes it.
pub const NEW_DATA: &str = "minikv.data.new";
/// The next data file while `repair` writes it.
pub const REPAIRED: &str = "minikv.data.repaired";
/// Written once when the store is made, and taken away while `repair` puts another file there. If this is there and the data isn't, the data was lost.
pub const NOTE: &str = "minikv.note";

pub(crate) const NOTE_TEXT: &[u8] =
    b"This folder is a store of the program minikv. What was stored is in the file
minikv.data. This note is here so that minikv can tell if that file gets lost.
";

/// Takes a key and its value.
pub type Take<'a> = &'a mut dyn FnMut(&[u8], &[u8]) -> Result<()>;
/// Takes a key, its value and when it ends.
type Add<'a> = &'a mut dyn FnMut(&[u8], &[u8], Option<Time>) -> Result<()>;

/// Opens the data file. `None` if no store was ever made here.
pub(crate) fn open_data<F: Folder>(folder: &F, write: bool) -> Result<Option<F::File>> {
    if folder.exists(journal::FILE).doing("opening the store")? {
        let what = "this folder belongs to a node: only the node itself changes it";
        return Err(Error::Refused(what.into()));
    }
    if let Some(file) = folder.open(DATA, write).doing("opening the store")? {
        return Ok(Some(file));
    }
    if folder.exists(NOTE).doing("opening the store")? {
        return Err(Error::Lost(format!("the file {DATA} is missing")));
    }
    Ok(None)
}

/// What a stopped node knows, if this is the folder of one.
fn list_of_node<F: Folder>(folder: &F) -> Result<Option<Listing<F::File>>> {
    let file = folder.open(journal::FILE, false);
    let Some(file) = file.doing("opening the folder of the node")? else {
        return Ok(None);
    };
    if !folder
        .share(&file)
        .doing("opening the folder of the node")?
    {
        let what = "the node of this folder is running: ask it, or stop it first";
        return Err(Error::Refused(what.into()));
    }
    let (mut places, writes) = journal::settled_places::<F>(&file)?;
    make_safe(&file)?;
    // The nodes agree on one end for each key. This one doesn't run, so only our clock can tell.
    leave_out_ended(&mut places, folder.now());
    // The node only adds to its file. It may start while somebody still prints.
    folder.unshare(&file).doing("reading the store")?;
    let value_at = journal::value_at::<F>;
    Ok(Some(Listing {
        file,
        writes,
        places,
        value_at,
    }))
}

pub fn get<F: Folder>(folder: &F, key: &[u8]) -> Result<Option<Vec<u8>>> {
    if let Some(list) = list_of_node(folder)? {
        let place = list.places.get(key);
        let value = place.map(|place| (list.value_at)(&list.file, key, *place));
        return value.transpose();
    }
    let Some(file) = open_data(folder, false)? else {
        return Ok(None);
    };
    let mut found = None;
    format::check(&file, NAME, &mut |change| {
        if change.key == key {
            found = change.value.map(|value| (value.to_vec(), change.place));
        }
    })?;
    make_safe(&file)?;
    let now = folder.now();
    Ok(found.and_then(|(value, place)| (!place.has_ended(now)).then_some(value)))
}

/// Stores `new` under the key, but only if its value is `old` now. Says the number of this write, or `None`
/// if nothing was changed. Needs the lock for itself, so that nobody comes in between.
pub fn swap<F: Folder>(folder: &F, key: &[u8], old: &[u8], new: &[u8]) -> Result<Option<u64>> {
    let Some(file) = open_data(folder, true)? else {
        return Ok(None);
    };
    let mut newest = None;
    let (checked, sizes) = check_and_measure(folder, &file, &mut |change| {
        if change.key == key {
            newest = (change.value == Some(old)).then_some(change.place);
        }
    })?;
    if newest.is_none_or(|place| place.has_ended(folder.now())) {
        // Like the answer of a `get`, a no must still be right after the power fails.
        make_safe(&file)?;
        return Ok(None);
    }
    let mut writer = Writer::of_file(folder, file, checked, sizes)?;
    let mut batch = Batch::default();
    batch.put(key, new, None);
    writer.write(&batch)?;
    Ok(Some(writer.writes()))
}

/// The whole store as it was at one moment. What it points at never changes any more: writers only add
/// to the file behind it, and `compact` makes a new file while this one stays open here.
pub struct Listing<F> {
    file: F,
    /// The number of the last write.
    writes: u64,
    places: BTreeMap<Vec<u8>, Place>,
    /// The way to read one of them.
    value_at: fn(&F, &[u8], Place) -> Result<Vec<u8>>,
}

/// Which keys of a [`Listing`] are wanted.
#[derive(Clone, Copy)]
pub struct Part<'a> {
    /// Only those behind this one. It needn't be there.
    pub after: Option<&'a [u8]>,
    /// The first ones of them, so many at most.
    pub limit: usize,
}

impl Part<'_> {
    pub const ALL: Part<'static> = Part {
        after: None,
        limit: usize::MAX,
    };
}

/// `None` if there is no store.
pub fn list<F: Folder>(folder: &F) -> Result<Option<Listing<F::File>>> {
    if let Some(list) = list_of_node(folder)? {
        return Ok(Some(list));
    }
    let Some(file) = open_data(folder, false)? else {
        return Ok(None);
    };
    let (checked, mut places) = check_and_list(&file)?;
    make_safe(&file)?;
    leave_out_ended(&mut places, folder.now());
    let value_at = format::value_at;
    Ok(Some(Listing {
        file,
        writes: checked.state.writes,
        places,
        value_at,
    }))
}

impl<F: DataFile> Listing<F> {
    /// Hands over every key of this part and its value, sorted by the bytes of the keys. Needs no lock.
    pub fn each(&self, part: Part<'_>, take: Take<'_>) -> Result<()> {
        let from = part.after.map_or(Bound::Unbounded, Bound::Excluded);
        let places = self.places.range::<[u8], _>((from, Bound::Unbounded));
        for (key, place) in places.take(part.limit) {
            take(key, &(self.value_at)(&self.file, key, *place)?)?;
        }
        Ok(())
    }

    /// How many keys start with these bytes?
    pub fn count(&self, prefix: &[u8]) -> usize {
        let from = self
            .places
            .range::<[u8], _>((Bound::Included(prefix), Bound::Unbounded));
        from.take_while(|(key, _)| key.starts_with(prefix)).count()
    }

    pub fn file(&self) -> &F {
        &self.file
    }

    pub fn writes(&self) -> u64 {
        self.writes
    }

    /// Makes a store with the same content in a folder where nothing is. Needs no lock. As long as the data
    /// file isn't whole and safe, the store there is one whose data file is missing.
    pub fn write_copy(&self, to: &impl Folder) -> Result<()> {
        const DOING: &str = "making the copy, so there is none";
        write_note(to, NOTE_TEXT)
            .and_then(|()| to.sync())
            .doing(DOING)?;
        make_file(to, &STORE, None, self.writes, &mut |add| {
            for (key, place) in &self.places {
                add(key, &(self.value_at)(&self.file, key, *place)?, place.until)?;
            }
            Ok(())
        })
        .map_err(|e| match e {
            Error::Io(_, e) => Error::Io(DOING.into(), e),
            e => e,
        })?;
        to.sync().doing(DOING)
    }
}

/// A writer that was killed may have left changes that aren't safe yet. What we show must not be gone
/// after the power fails.
fn make_safe<D: DataFile>(file: &D) -> Result<()> {
    synced(file.sync())
}

/// Somebody who only reads can't make anything safe on a disk that takes no changes.
pub(crate) fn synced(done: std::io::Result<()>) -> Result<()> {
    use std::io::ErrorKind::{InvalidInput, ReadOnlyFilesystem, Unsupported};
    match done {
        Err(e) if !matches!(e.kind(), InvalidInput | ReadOnlyFilesystem | Unsupported) => {
            Err(e).doing("reading the store")
        }
        _ => Ok(()),
    }
}

/// Hands every change to `visit`. The sizes come along if they may be needed.
fn check_and_measure<F: Folder>(
    folder: &F,
    file: &F::File,
    visit: &mut dyn FnMut(&Change<'_>),
) -> Result<(Checked, Option<Sizes>)> {
    let big = file.size().doing("reading the store")? > folder.small_file();
    let mut sizes = big.then(Sizes::default);
    let checked = format::check(file, NAME, &mut |change| {
        visit(&change);
        if let Some(sizes) = &mut sizes {
            sizes.add_change(change);
        }
    })?;
    Ok((checked, sizes))
}

fn leave_out_ended(places: &mut BTreeMap<Vec<u8>, Place>, now: Time) {
    places.retain(|_, place| !place.has_ended(now));
}

/// Where the newest value of each key is, also if it has ended.
fn check_and_list<D: DataFile>(file: &D) -> Result<(Checked, BTreeMap<Vec<u8>, Place>)> {
    let mut places = BTreeMap::new();
    let checked = format::check(file, NAME, &mut |change| {
        if change.value.is_none() {
            places.remove(change.key);
        } else if let Some(place) = places.get_mut(change.key) {
            *place = change.place;
        } else {
            places.insert(change.key.to_vec(), change.place);
        }
    })?;
    Ok((checked, places))
}

/// How many bytes of the data file still count. Every command that changes something asks this, so it
/// has to be quick with a million keys too: a sorted list is much quicker to make than a map. And it is
/// for this one question only, so a hash stands for a key.
#[derive(Default)]
struct Sizes {
    /// The newest entry of each key up to `looked`, sorted. Behind it, whatever came since then.
    list: Vec<Size>,
    looked: usize,
    /// What `list` up to `looked` came to, before the first time that one of its keys ends.
    sum: u64,
    next_end: Time,
    /// No entry is longer.
    longest: u32,
}

struct Size {
    key_hash: u64,
    /// 0 if the key was taken away.
    len: u32,
    until: Time,
}

impl Sizes {
    fn of_file<D: DataFile>(file: &D) -> Result<Sizes> {
        let mut sizes = Sizes::default();
        format::check(file, NAME, &mut |change| sizes.add_change(change))?;
        Ok(sizes)
    }

    fn add_change(&mut self, change: Change<'_>) {
        let len = change.value.map_or(0, |_| change.place.len);
        self.add(change.key, len, change.place.until);
    }

    /// `len` is 0 if the key was taken away.
    fn add(&mut self, key: &[u8], len: u32, until: Option<Time>) {
        self.list.push(Size {
            key_hash: crc::update(crc::START, key),
            len,
            until: until.unwrap_or(Time::MAX),
        });
        self.longest = self.longest.max(len);
        // The list must not get much longer than the store has keys.
        if self.list.len() > 2 * self.looked + 1_000_000 {
            self.keep_newest();
        }
    }

    fn keep_newest(&mut self) {
        // Entries of one key stay in their order.
        self.list.sort_by_key(|size| size.key_hash);
        let mut kept = 0;
        for i in 0..self.list.len() {
            let newer = self.list.get(i + 1);
            if newer.is_some_and(|newer| newer.key_hash == self.list[i].key_hash) {
                continue;
            }
            if self.list[i].len > 0 {
                self.list.swap(kept, i);
                kept += 1;
            }
        }
        self.list.truncate(kept);
        self.looked = kept;
        self.next_end = 0;
    }

    /// Do at least `bytes` still count?
    fn are_at_least(&mut self, bytes: u64, now: Time) -> bool {
        // Often there is no need to look closely: each new change took away one old entry at most.
        let gone = (self.list.len() - self.looked) as u64 * self.longest as u64;
        if now < self.next_end && self.sum.saturating_sub(gone) >= bytes {
            return true;
        }
        self.keep_newest();
        let there = self.list.iter().filter(|size| now < size.until);
        (self.sum, self.next_end) = there.fold((0, Time::MAX), |(sum, end), size| {
            (sum + size.len as u64, end.min(size.until))
        });
        self.sum >= bytes
    }
}

/// Changes a store. After an error it must not be used any more.
pub struct Writer<'f, F: Folder> {
    folder: &'f F,
    log: Log<F::File>,
    /// Only for a file that isn't small.
    sizes: Option<Sizes>,
    /// Making the file small failed. Not once more before it has got this big.
    try_again_at: u64,
}

/// Changes that will be written together.
#[derive(Default)]
pub struct Batch {
    changes: Vec<BatchChange>,
    bytes: usize,
    /// Each change is a write of its own. They only share the waiting for the disk.
    own: bool,
}

struct BatchChange {
    key: Vec<u8>,
    /// `None` takes the key away.
    value: Option<Vec<u8>>,
    /// The key ends this many seconds after it is written.
    seconds: Option<u64>,
}

impl Batch {
    /// For lines of `load`: changes that don't belong together. If the file gets damaged later, `repair` can
    /// go back to each of them.
    pub fn of_lines() -> Batch {
        Batch {
            own: true,
            ..Batch::default()
        }
    }

    /// With `seconds`, the key ends that long after it is written.
    pub fn put(&mut self, key: &[u8], value: &[u8], seconds: Option<u64>) {
        self.bytes += key.len() + value.len();
        self.changes.push(BatchChange {
            key: key.to_vec(),
            value: Some(value.to_vec()),
            seconds,
        });
    }

    pub fn del(&mut self, key: &[u8]) {
        self.bytes += key.len();
        self.changes.push(BatchChange {
            key: key.to_vec(),
            value: None,
            seconds: None,
        });
    }

    /// Does the group have to keep each change apart?
    fn keeps_all(&self) -> bool {
        self.own && self.changes.len() > 1
    }

    /// What goes into the file: all of them, or without those that a later one replaces.
    fn to_write(&self) -> Vec<&BatchChange> {
        if self.keeps_all() {
            self.changes.iter().collect()
        } else {
            self.last_ones()
        }
    }

    fn last_ones(&self) -> Vec<&BatchChange> {
        let numbers: HashMap<&[u8], usize> = self
            .changes
            .iter()
            .enumerate()
            .map(|(i, change)| (&change.key[..], i))
            .collect();
        self.changes
            .iter()
            .enumerate()
            .filter(|(i, change)| numbers[&change.key[..]] == *i)
            .map(|(_, change)| change)
            .collect()
    }

    pub fn len(&self) -> usize {
        self.changes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// About so many bytes will go into the file, or fewer.
    pub fn bytes(&self) -> usize {
        self.bytes + self.changes.len() * 24
    }
}

impl<'f, F: Folder> Writer<'f, F> {
    /// Checks the store, or makes a new one.
    pub fn open(folder: &'f F) -> Result<Self> {
        let file = match open_data(folder, true)? {
            Some(file) => file,
            None => make_file(folder, &STORE, None, 0, &mut |_| Ok(()))?.0,
        };
        let (checked, sizes) = check_and_measure(folder, &file, &mut |_| {})?;
        Self::of_file(folder, file, checked, sizes)
    }

    fn of_file(
        folder: &'f F,
        file: F::File,
        checked: Checked,
        sizes: Option<Sizes>,
    ) -> Result<Self> {
        clean_up(folder);
        make_name_safe(folder)?;
        Ok(Writer {
            folder,
            log: Log::new(file, checked),
            sizes,
            try_again_at: 0,
        })
    }

    /// The number of the last write.
    pub fn writes(&self) -> u64 {
        self.log.state().writes
    }

    /// Call this after the lock was given away for a while: somebody else may have changed the store.
    pub fn refresh(&mut self) -> Result<()> {
        if !self.nothing_changed().doing("reading the store")? {
            let file = open_data(self.folder, true)?
                .ok_or_else(|| Error::Lost(format!("the file {DATA} is missing")))?;
            let (checked, sizes) = check_and_measure(self.folder, &file, &mut |_| {})?;
            make_name_safe(self.folder)?;
            self.log = Log::new(file, checked);
            self.sizes = sizes;
            self.try_again_at = 0;
        }
        Ok(())
    }

    /// How big the file is.
    pub fn size(&self) -> u64 {
        self.log.state().end
    }

    fn nothing_changed(&self) -> std::io::Result<bool> {
        // A longer file can hold a group that a stopped program left, whole but without its slot. It
        // counts, and `get` may have shown it already.
        let (file, checked) = (&self.log.file, self.log.checked);
        if checked.unfinished
            || !self.folder.is_current(DATA, file)?
            || file.size()? != checked.state.end
        {
            return Ok(false);
        }
        for state in [checked.before, checked.state] {
            let mut slot = [0; STATE_LEN];
            file.read_at(&mut slot, state.slot_at())?;
            if slot != state.to_bytes() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Carries out the changes, all or none. When this returns, they are safe, and so is everything
    /// that was written before them, also if there are no changes.
    pub fn write(&mut self, batch: &Batch) -> Result<()> {
        self.log.settle(self.folder).doing("writing to the store")?;
        if batch.is_empty() {
            return self.log.file.sync().doing("writing to the store");
        }
        let before = self.log.state();
        let mut group = GroupWriter::new(before);
        group.own = batch.keeps_all();
        let now = self.folder.now();
        for change in batch.to_write() {
            let until = change
                .seconds
                .map(|s| now.saturating_add(s.saturating_mul(1000)));
            let from = group.bytes.len();
            group.change(&change.key, change.value.as_deref(), until);
            if let Some(sizes) = &mut self.sizes {
                let len = change
                    .value
                    .as_ref()
                    .map_or(0, |_| group.bytes.len() - from);
                sizes.add(&change.key, len as u32, until);
            }
        }
        let writes = before
            .writes
            .checked_add(batch.len() as u64)
            .ok_or_else(|| Error::Damaged("the number of the last write is too big".into()))?;
        group.end(before.groups + 1, writes);
        let state = group.state(before.groups + 1, writes);
        self.log.add(&group.bytes, state)?;
        // The change is made. If this fails, a later one tries again.
        let _ = self.make_small_if_too_big();
        Ok(())
    }

    /// Too big is: more than four times what still counts, and a bit.
    fn make_small_if_too_big(&mut self) -> Result<()> {
        let (end, small) = (self.log.state().end, self.folder.small_file());
        if end <= small || end < self.try_again_at {
            return Ok(());
        }
        if self.sizes.is_none() {
            self.sizes = Some(Sizes::of_file(&self.log.file)?);
        }
        let sizes = self.sizes.as_mut().unwrap();
        if sizes.are_at_least((end - small).div_ceil(4), self.folder.now()) {
            return Ok(());
        }
        self.try_again_at = end + end / 4;
        self.rewrite(true)?;
        self.try_again_at = 0;
        Ok(())
    }

    /// Writes a new file with only what is there now, and puts it in place of the old one.
    pub fn compact(&mut self) -> Result<()> {
        self.rewrite(false)
    }

    /// `by_itself`: nobody said `compact`, so nobody may lose their access to the file.
    fn rewrite(&mut self, by_itself: bool) -> Result<()> {
        let (checked, mut places) = check_and_list(&self.log.file)?;
        leave_out_ended(&mut places, self.folder.now());
        let old = &self.log.file;
        let writes = checked.state.writes;
        let like = Some(Like {
            file: old,
            same_access: by_itself,
        });
        let (file, checked) = make_file(self.folder, &STORE, like, writes, &mut |add| {
            for (key, place) in &places {
                add(key, &format::value_at(old, key, *place)?, place.until)?;
            }
            Ok(())
        })?;
        self.log = Log::new(file, checked);
        self.sizes = None;
        self.folder.sync().doing("compacting the store")
    }
}

/// A `compact` or `repair` that was stopped leaves its new file behind. Nobody needs it once the store is
/// known to be fine, but it takes room.
pub(crate) fn clean_up<F: Folder>(folder: &F) {
    for name in [NEW_DATA, REPAIRED] {
        if let Ok(true) = folder.exists(name) {
            let _ = folder.remove(name);
        }
    }
}

/// Without the note, somebody was stopped who put the data file there, and its name may not be safe yet.
fn make_name_safe<F: Folder>(folder: &F) -> Result<()> {
    if !folder.exists(NOTE).doing("opening the store")? {
        finish_making(folder, NOTE_TEXT).doing("making the store")?;
    }
    Ok(())
}

/// The file that a new one comes in place of. The new one gets the same rights, and the same owner as
/// far as we may do that.
struct Like<'a, D> {
    file: &'a D,
    /// Rather fail than take the access away from somebody.
    same_access: bool,
}

/// The names that belong to a kind of store.
pub struct Kind {
    /// Its file, and the next one while that is written.
    pub data: &'static str,
    pub new_data: &'static str,
    pub format: &'static Name,
}

const STORE: Kind = Kind {
    data: DATA,
    new_data: NEW_DATA,
    format: NAME,
};

/// Makes a whole data file under another name, and gives it its name when it is safe and checks out.
fn make_file<F: Folder>(
    folder: &F,
    kind: &Kind,
    old: Option<Like<'_, F::File>>,
    writes: u64,
    fill: &mut dyn FnMut(Add<'_>) -> Result<()>,
) -> Result<(F::File, Checked)> {
    let made = fill_new_file(folder, kind, old, writes, fill);
    if made.is_err() {
        let _ = folder.remove(kind.new_data);
    }
    made
}

/// The first file of a kind of store, with these keys and values as its first group.
pub fn make_first_file<F: Folder>(
    folder: &F,
    kind: &Kind,
    note: &[u8],
    changes: &[(&[u8], &[u8])],
) -> Result<F::File> {
    let writes = changes.len() as u64;
    let (file, _) = make_file(folder, kind, None, writes, &mut |add| {
        changes.iter().try_for_each(|(k, v)| add(k, v, None))
    })?;
    finish_making(folder, note).doing("making the store")?;
    Ok(file)
}

fn fill_new_file<F: Folder>(
    folder: &F,
    kind: &Kind,
    old: Option<Like<'_, F::File>>,
    writes: u64,
    fill: &mut dyn FnMut(Add<'_>) -> Result<()>,
) -> Result<(F::File, Checked)> {
    const DOING: &str = "writing a new file for the store";
    let file = folder
        .create(kind.new_data, old.as_ref().map(|old| old.file))
        .doing(DOING)?;
    if let Some(old) = old.filter(|old| old.same_access) {
        if !folder.same_access(old.file, &file).doing(DOING)? {
            return Err(std::io::ErrorKind::PermissionDenied.into()).doing(DOING);
        }
    }
    let mut group = GroupWriter::new(State::EMPTY);
    fill(&mut |key, value, until| {
        group.change(key, Some(value), until);
        if group.bytes.len() >= 1 << 20 {
            let (bytes, at) = group.take();
            file.write_at(&bytes, at).doing(DOING)?;
        }
        Ok(())
    })?;
    group.end(1, writes);
    let first = group.state(1, writes);
    let (bytes, at) = group.take();
    file.write_at(&bytes, at).doing(DOING)?;
    file.write_at(&format::head(kind.format, State::EMPTY, first), 0)
        .doing(DOING)?;
    file.sync().doing(DOING)?;
    let checked = format::check(&file, kind.format, &mut |_| {})?;
    if checked.state != first {
        return Err(std::io::Error::other("it reads back differently")).doing(DOING);
    }
    folder.rename(kind.new_data, kind.data).doing(DOING)?;
    Ok((file, checked))
}

/// The data file is there. The note comes after it, and only when all names are safe.
pub fn finish_making<F: Folder>(folder: &F, text: &[u8]) -> std::io::Result<()> {
    folder.sync()?;
    folder.sync_parents()?;
    write_note(folder, text)?;
    folder.sync()
}

fn write_note<F: Folder>(folder: &F, text: &[u8]) -> std::io::Result<()> {
    let note = folder.create(NOTE, None)?;
    note.write_at(text, 0)?;
    note.sync()
}
