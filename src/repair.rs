//! How a damaged store works again.
//!
//! A new file gets the start of the log up to the first write that is damaged. When it is whole and safe,
//! it takes the place of the damaged one, in one step. Before that, the damaged file gets a second name,
//! so there is no moment at which it has none, and none at which there is no data file.
//!
//! The note goes away before that step, and comes back when the new name is safe. So if `repair` is stopped
//! in between, the next writer sees that it has to make the name safe before it says `ok`.
//!
//! Like in [`store`](crate::store), whoever calls this holds the folder's lock.

use std::io::{self, ErrorKind};

use crate::error::{Doing, Error, Result};
use crate::folder::{DataFile, Folder};
use crate::format::{self, GoodPart, Name, Promised, State, LOG_START, NAME};
use crate::node::journal;
use crate::store::{self, DATA, NEW_DATA, NOTE, NOTE_TEXT, REPAIRED};

pub struct Repaired {
    /// The last write that is there.
    pub writes: u64,
    /// What a person should know. `None` if nothing was damaged.
    pub message: Option<String>,
}

const DOING: &str = "repairing the store, so nothing was changed";
const STEP: usize = 1 << 20;

pub fn no_store() -> Error {
    Error::Refused("there is no store in this folder, so there is nothing to repair".into())
}

pub fn repair<F: Folder>(folder: &F) -> Result<Repaired> {
    let file = match store::open_data(folder, false) {
        Ok(file) => file.ok_or_else(no_store)?,
        Err(Error::Damaged(what)) => return Err(hopeless(&what)),
        Err(e) => return Err(e),
    };
    let what = match format::check(&file, NAME, &mut |_| {}) {
        Ok(checked) => {
            // Perhaps an earlier `repair` was stopped just before the end, or a writer was.
            store::synced(file.sync())?;
            store::synced(folder.sync())?;
            return Ok(Repaired {
                writes: checked.state.writes,
                message: None,
            });
        }
        Err(Error::Damaged(what)) => what,
        Err(e) => return Err(e),
    };
    if is_of_node(&file)? {
        return Err(hopeless("the file belongs to a node"));
    }

    // If the disk fails somewhere, that is no damage to work with, wherever it is.
    same_bytes(&file, &file).doing("reading the store")?;

    let salvage = format::salvage(&file)?;
    let new = folder.open(NEW_DATA, false).doing(DOING)?;
    let least = salvage.good.as_ref().map(|good| good.state.writes);
    let whole_new = match &new {
        Some(new) => all_of_it(new, salvage.promised)?.filter(|new| Some(new.state.writes) > least),
        None => None,
    };
    let (from, good) = match (&new, whole_new, salvage.good) {
        (Some(new), Some(whole), _) => (new, whole),
        (_, _, Some(good)) => (&file, good),
        _ => return Err(hopeless(&what)),
    };
    let new_is_needed = !std::ptr::eq(from, &file);

    let mut undo = Undo::default();
    let name = match replace(folder, &file, from, &good, new_is_needed, &mut undo) {
        Ok(name) => name,
        Err(e) => {
            undo.all(folder, &file);
            return Err(e).doing(DOING);
        }
    };
    let unsure = "repairing the store, so it is not sure that this was done";
    folder.sync().doing(unsure)?;
    folder.sync_parents().doing(unsure)?;
    // Without the note the next writer makes one, so this is no reason to fail.
    let _ = store::finish_making(folder, NOTE_TEXT);
    store::clean_up(folder);

    let writes = good.state.writes;
    let lost = match salvage.promised {
        Promised::Exactly(last) if last <= writes => "No write was lost".into(),
        Promised::Exactly(last) if last == writes + 1 => format!("Write {last} was lost"),
        Promised::Exactly(last) => format!("The writes from {} to {last} were lost", writes + 1),
        Promised::AtLeast(last) if last > writes => {
            let first = writes + 1;
            format!("The writes from {first} to {last} were lost, and later ones if there were any")
        }
        _ => format!(
            "Writes after {writes} were lost if there were any: the file no longer says that"
        ),
    };
    Ok(Repaired {
        writes,
        message: Some(format!(
            "the store was damaged: {what}. {lost}. The damaged file is now {name}"
        )),
    })
}

fn hopeless(what: &str) -> Error {
    Error::Refused(format!(
        "the store is damaged: {what}. There is no moment any more that can be brought back for sure, so \
         nothing was changed; put back a backup of the folder"
    ))
}

/// The log of a node looks the same, but its changes mean something else.
fn is_of_node<D: DataFile>(file: &D) -> Result<bool> {
    let mut name: Name = [0; 16];
    file.read_at(&mut name, 0).doing("reading the store")?;
    Ok(name == *journal::NAME)
}

/// A `compact` that was stopped can leave a new file that is whole, with everything that was there. It
/// counts only if it is sure that no write is missing in it.
fn all_of_it<D: DataFile>(new: &D, promised: Promised) -> Result<Option<GoodPart>> {
    match format::check(new, NAME, &mut |_| {}) {
        Ok(checked) if promised == Promised::Exactly(checked.state.writes) => Ok(Some(GoodPart {
            state: checked.state,
            before: checked.before,
            instead: Vec::new(),
        })),
        Ok(_) | Err(Error::Damaged(_)) => Ok(None),
        Err(e) => Err(e),
    }
}

/// What to take back if it can't be finished.
#[derive(Default)]
struct Undo {
    /// The second name of the damaged file, if it was made just now.
    second_name: Option<String>,
    /// The new name of the file that a stopped `compact` left.
    new_data: Option<String>,
    note: bool,
}

impl Undo {
    fn all<F: Folder>(self, folder: &F, damaged: &F::File) {
        let _ = folder.remove(REPAIRED);
        // Only if the damaged file still has its first name.
        if let (Some(name), Ok(true)) = (self.second_name, folder.is_current(DATA, damaged)) {
            let _ = folder.remove(&name);
        }
        if let Some(name) = self.new_data {
            let _ = folder.rename(&name, NEW_DATA);
        }
        if self.note {
            let _ = store::finish_making(folder, NOTE_TEXT);
        }
    }
}

/// Puts a file with the good part in place of the damaged one. Says which name that one has now.
fn replace<F: Folder>(
    folder: &F,
    damaged: &F::File,
    from: &F::File,
    good: &GoodPart,
    new_is_needed: bool,
    undo: &mut Undo,
) -> io::Result<String> {
    let name = second_name(folder, damaged, undo)?;
    let file = folder.create(REPAIRED, Some(damaged))?;
    copy(from, &file, LOG_START, good.state.end)?;
    for (at, bytes) in &good.instead {
        file.write_at(bytes, *at)?;
    }
    file.write_at(&format::head(NAME, good.before, good.state), 0)?;
    file.sync()?;
    let right = |state: State, before: State| state == good.state && before == good.before;
    match format::check(&file, NAME, &mut |_| {}) {
        Ok(checked) if right(checked.state, checked.before) => {}
        _ => return Err(io::Error::other("the new file reads back differently")),
    }
    if !new_is_needed && folder.exists(NEW_DATA)? {
        // Nobody can tell what is in it, so it stays too. The next change would take it away.
        let aside = free_name(folder, NEW_DATA)?;
        folder.rename(NEW_DATA, &aside)?;
        undo.new_data = Some(aside);
    }
    if folder.exists(NOTE)? {
        undo.note = true;
        folder.remove(NOTE)?;
    }
    folder.sync()?;
    folder.rename(REPAIRED, DATA)?;
    Ok(name)
}

fn numbered(name: &str, number: usize) -> String {
    format!("{name}.damaged-{number}")
}

fn free_name<F: Folder>(folder: &F, name: &str) -> io::Result<String> {
    let mut number = 1;
    while folder.exists(&numbered(name, number))? {
        number += 1;
    }
    Ok(numbered(name, number))
}

/// Gives the damaged file a second name that nobody has. If a `repair` was stopped, it has one already.
fn second_name<F: Folder>(folder: &F, damaged: &F::File, undo: &mut Undo) -> io::Result<String> {
    let mut number = 1;
    loop {
        let name = numbered(DATA, number);
        number += 1;
        if folder.exists(&name)? {
            if has_bytes_of(folder, &name, damaged).unwrap_or(false) {
                return Ok(name);
            }
            continue;
        }
        match folder.link(DATA, &name) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(_) => {
                // Not every disk can do that. Then it has to be a copy, which gets the name when it is whole.
                let file = folder.create(REPAIRED, Some(damaged))?;
                copy(damaged, &file, 0, damaged.size()?)?;
                file.sync()?;
                folder.rename(REPAIRED, &name)?;
            }
        }
        undo.second_name = Some(name.clone());
        return Ok(name);
    }
}

fn copy<D: DataFile>(from: &D, to: &D, mut at: u64, end: u64) -> io::Result<()> {
    let mut bytes = vec![0; STEP];
    while at < end {
        let step = (end - at).min(STEP as u64) as usize;
        let got = from.read_at(&mut bytes[..step], at)?;
        if got == 0 {
            // The rest comes from somewhere else, or the check of the new file will tell.
            break;
        }
        to.write_at(&bytes[..got], at)?;
        at += got as u64;
    }
    Ok(())
}

fn has_bytes_of<F: Folder>(folder: &F, name: &str, file: &F::File) -> io::Result<bool> {
    match folder.open(name, false)? {
        Some(other) => same_bytes(&other, file),
        None => Ok(false),
    }
}

fn same_bytes<D: DataFile>(other: &D, file: &D) -> io::Result<bool> {
    let size = file.size()?;
    if other.size()? != size {
        return Ok(false);
    }
    let (mut a, mut b) = (vec![0; STEP], vec![0; STEP]);
    let mut at = 0;
    while at < size {
        let got = file.read_at(&mut a, at)?;
        if got == 0 || other.read_at(&mut b, at)? != got || a[..got] != b[..got] {
            return Ok(false);
        }
        at += got as u64;
    }
    Ok(true)
}
