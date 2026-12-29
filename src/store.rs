//! What is written when, so that an `ok` holds, and what is read.
//!
//! Whoever calls this holds the folder's lock. Only a [`Listing`] needs none: nobody may print while
//! holding the lock, because whoever reads the output may be waiting for the same lock.

use std::collections::BTreeMap;

use crate::error::{Doing, Error, Result};
use crate::folder::{DataFile, Folder};
use crate::format::{self, Checked, GroupWriter, Place, State, LOG_START, STATE_LEN};

/// Everything that was stored.
pub const DATA: &str = "minikv.data";
/// The next data file while `compact` writes it.
pub const NEW_DATA: &str = "minikv.data.new";
/// Written once when the store is made. If this is there and the data isn't, the data was lost.
pub const NOTE: &str = "minikv.note";

const NOTE_TEXT: &[u8] =
    b"This folder is a store of the program minikv. What was stored is in the file
minikv.data. This note is here so that minikv can tell if that file gets lost.
";

/// Takes a key and its value.
pub type Take<'a> = &'a mut dyn FnMut(&[u8], &[u8]) -> Result<()>;

/// Opens the data file. `None` if no store was ever made here.
fn open_data<F: Folder>(folder: &F, write: bool) -> Result<Option<F::File>> {
    if let Some(file) = folder.open(DATA, write).doing("opening the store")? {
        return Ok(Some(file));
    }
    if folder.exists(NOTE).doing("opening the store")? {
        return Err(Error::Damaged(format!("the file {DATA} is missing")));
    }
    Ok(None)
}

pub fn get<F: Folder>(folder: &F, key: &[u8]) -> Result<Option<Vec<u8>>> {
    let Some(file) = open_data(folder, false)? else {
        return Ok(None);
    };
    let mut found = None;
    format::check(&file, &mut |change| {
        if change.key == key {
            found = change.value.map(<[u8]>::to_vec);
        }
    })?;
    make_safe(&file)?;
    Ok(found)
}

/// The whole store as it was at one moment. What it points at never changes any more: writers only add
/// to the file behind it, and `compact` makes a new file while this one stays open here.
pub struct Listing<F> {
    file: F,
    places: BTreeMap<Vec<u8>, Place>,
}

/// `None` if there is no store.
pub fn list<F: Folder>(folder: &F) -> Result<Option<Listing<F::File>>> {
    let Some(file) = open_data(folder, false)? else {
        return Ok(None);
    };
    let (_, places) = check_and_list(&file)?;
    make_safe(&file)?;
    Ok(Some(Listing { file, places }))
}

impl<F: DataFile> Listing<F> {
    /// Hands over every key and its value, sorted by the bytes of the keys. Needs no lock.
    pub fn each(&self, take: Take<'_>) -> Result<()> {
        for (key, place) in &self.places {
            take(key, &format::value_at(&self.file, key, *place)?)?;
        }
        Ok(())
    }
}

/// A writer that was killed may have left changes that aren't safe yet. What we show must not be gone
/// after the power fails.
fn make_safe<D: DataFile>(file: &D) -> Result<()> {
    use std::io::ErrorKind::{InvalidInput, ReadOnlyFilesystem, Unsupported};
    match file.sync() {
        Err(e) if !matches!(e.kind(), InvalidInput | ReadOnlyFilesystem | Unsupported) => {
            Err(e).doing("reading the store")
        }
        _ => Ok(()),
    }
}

/// Where the value of each key is.
fn check_and_list<D: DataFile>(file: &D) -> Result<(Checked, BTreeMap<Vec<u8>, Place>)> {
    let mut places = BTreeMap::new();
    let checked = format::check(file, &mut |change| {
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

/// Changes a store. After an error it must not be used any more.
pub struct Writer<'f, F: Folder> {
    folder: &'f F,
    file: F::File,
    checked: Checked,
    /// Nothing was written through this `Writer` yet.
    fresh: bool,
}

/// Changes that will be written together.
#[derive(Default)]
pub struct Batch {
    changes: Vec<(Vec<u8>, Option<Vec<u8>>)>,
    bytes: usize,
}

impl Batch {
    pub fn put(&mut self, key: &[u8], value: &[u8]) {
        self.bytes += key.len() + value.len();
        self.changes.push((key.to_vec(), Some(value.to_vec())));
    }

    pub fn del(&mut self, key: &[u8]) {
        self.bytes += key.len();
        self.changes.push((key.to_vec(), None));
    }

    pub fn len(&self) -> usize {
        self.changes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

impl<'f, F: Folder> Writer<'f, F> {
    /// Checks the store, or makes a new one.
    pub fn open(folder: &'f F) -> Result<Self> {
        let file = match open_data(folder, true)? {
            Some(file) => file,
            None => write_data(folder, None, 0, &mut |_| Ok(()))?.0,
        };
        let checked = format::check(&file, &mut |_| {})?;
        clean_up(folder);
        if !folder.exists(NOTE).doing("opening the store")? {
            finish_making(folder).doing("making the store")?;
        }
        Ok(Writer {
            folder,
            file,
            checked,
            fresh: true,
        })
    }

    /// The number of the last write.
    pub fn writes(&self) -> u64 {
        self.checked.state.writes
    }

    /// Call this after the lock was given away for a while: somebody else may have changed the store.
    pub fn refresh(&mut self) -> Result<()> {
        if !self.nothing_changed().doing("reading the store")? {
            let file = open_data(self.folder, true)?
                .ok_or_else(|| Error::Damaged(format!("the file {DATA} is missing")))?;
            self.checked = format::check(&file, &mut |_| {})?;
            self.file = file;
            self.fresh = true;
        }
        Ok(())
    }

    fn nothing_changed(&self) -> std::io::Result<bool> {
        // A longer file can hold a group that a stopped program left, whole but without its slot. It
        // counts, and `get` may have shown it already.
        if self.checked.unfinished
            || !self.folder.is_current(DATA, &self.file)?
            || self.file.size()? != self.checked.state.end
        {
            return Ok(false);
        }
        for state in [self.checked.before, self.checked.state] {
            let mut slot = [0; STATE_LEN];
            self.file.read_at(&mut slot, state.slot_at())?;
            if slot != state.to_bytes() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Carries out the changes, all or none. When this returns, they are safe.
    pub fn write(&mut self, batch: &Batch) -> Result<()> {
        if batch.is_empty() {
            return Ok(());
        }
        self.settle().doing("writing to the store")?;
        let before = self.checked.state;
        let mut group = GroupWriter::new(before);
        for (key, value) in &batch.changes {
            group.change(key, value.as_deref());
        }
        let writes = before
            .writes
            .checked_add(batch.len() as u64)
            .ok_or_else(|| Error::Damaged("the number of the last write is too big".into()))?;
        group.end(before.groups + 1, writes);
        let state = State {
            groups: before.groups + 1,
            writes,
            end: before.end + group.bytes.len() as u64,
            check: group.check(),
        };

        if let Err(e) = self.append(&group.bytes) {
            // Take away what got there. If this fails too, it is just something that was cut off.
            let _ = self.file.set_size(before.end);
            return Err(e).doing("writing to the store, so this change was not made");
        }
        self.write_slot(state)
            .doing("writing to the store, so it is not sure that this change was made")?;
        self.checked = Checked {
            state,
            before,
            unfinished: false,
        };
        Ok(())
    }

    fn append(&self, group: &[u8]) -> std::io::Result<()> {
        let end = self.checked.state.end;
        if self.file.size()? > end {
            self.file.set_size(end)?;
        }
        self.file.write_at(group, end)?;
        self.file.sync()
    }

    fn write_slot(&self, state: State) -> std::io::Result<()> {
        self.file.write_at(&state.to_bytes(), state.slot_at())?;
        self.file.sync()
    }

    /// Before the first change: whatever an earlier program began has to be safe first.
    fn settle(&mut self) -> std::io::Result<()> {
        if !self.fresh {
            return Ok(());
        }
        let Checked { state, before, .. } = self.checked;
        if state.groups == 1 {
            // The file is new. If whoever made it was stopped, its name may not be safe yet.
            self.folder.sync()?;
        }
        if self.checked.unfinished {
            // Written once more, because after a failed sync the system may take it for safe.
            let mut group = vec![0; (state.end - before.end) as usize];
            let got = self.file.read_at(&mut group, before.end)?;
            self.file.write_at(&group[..got], before.end)?;
            self.file.sync()?;
            self.write_slot(state)?;
            self.checked.unfinished = false;
        } else {
            // The same bytes once more, for the same reason. The next sync covers them.
            self.file.write_at(&state.to_bytes(), state.slot_at())?;
        }
        self.fresh = false;
        Ok(())
    }

    /// Writes a new file with only what is there now, and puts it in place of the old one.
    pub fn compact(&mut self) -> Result<()> {
        let (checked, places) = check_and_list(&self.file)?;
        let old = &self.file;
        let writes = checked.state.writes;
        let (file, checked) = write_data(self.folder, Some(old), writes, &mut |add| {
            for (key, place) in &places {
                add(key, &format::value_at(old, key, *place)?)?;
            }
            Ok(())
        })?;
        self.folder.sync().doing("compacting the store")?;
        self.checked = checked;
        self.file = file;
        self.fresh = true;
        Ok(())
    }
}

/// A `compact` that was stopped leaves its new file behind. Nobody needs it, but it takes room.
fn clean_up<F: Folder>(folder: &F) {
    if let Ok(true) = folder.exists(NEW_DATA) {
        let _ = folder.remove(NEW_DATA);
    }
}

/// Makes a whole data file under another name, and gives it its name when it is safe and checks out.
/// It belongs to the same user as `old` and has the same rights.
fn write_data<F: Folder>(
    folder: &F,
    old: Option<&F::File>,
    writes: u64,
    fill: &mut dyn FnMut(Take<'_>) -> Result<()>,
) -> Result<(F::File, Checked)> {
    let made = fill_new_data(folder, old, writes, fill);
    if made.is_err() {
        let _ = folder.remove(NEW_DATA);
    }
    made
}

fn fill_new_data<F: Folder>(
    folder: &F,
    old: Option<&F::File>,
    writes: u64,
    fill: &mut dyn FnMut(Take<'_>) -> Result<()>,
) -> Result<(F::File, Checked)> {
    const DOING: &str = "writing a new file for the store";
    let file = folder.create(NEW_DATA, old).doing(DOING)?;
    let mut at = LOG_START;
    let mut group = GroupWriter::new(State::EMPTY);
    fill(&mut |key, value| {
        group.change(key, Some(value));
        if group.bytes.len() >= 1 << 20 {
            file.write_at(&group.bytes, at).doing(DOING)?;
            at += group.bytes.len() as u64;
            group.bytes.clear();
        }
        Ok(())
    })?;
    group.end(1, writes);
    file.write_at(&group.bytes, at).doing(DOING)?;
    let first = State {
        groups: 1,
        writes,
        end: at + group.bytes.len() as u64,
        check: group.check(),
    };
    file.write_at(&format::head(first), 0).doing(DOING)?;
    file.sync().doing(DOING)?;
    let checked = format::check(&file, &mut |_| {})?;
    if checked.state != first {
        return Err(std::io::Error::other("it reads back differently")).doing(DOING);
    }
    folder.rename(NEW_DATA, DATA).doing(DOING)?;
    Ok((file, checked))
}

/// The data file is there. The note comes after it, and only when all names are safe.
fn finish_making<F: Folder>(folder: &F) -> std::io::Result<()> {
    folder.sync()?;
    folder.sync_parents()?;
    let note = folder.create(NOTE, None)?;
    note.write_at(NOTE_TEXT, 0)?;
    note.sync()?;
    folder.sync()
}
