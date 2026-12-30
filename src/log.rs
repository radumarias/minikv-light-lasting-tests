//! How a group gets behind the others in a data file, so that it is there whole or not at all. What
//! this looks like in the file is said in [`format`](crate::format).

use std::io;

use crate::error::{Doing, Result};
use crate::folder::{DataFile, Folder};
use crate::format::{Checked, State};

/// A data file that was checked. After an error it must not be used any more.
pub struct Log<D> {
    pub file: D,
    pub checked: Checked,
    /// Nothing was written through this `Log` yet.
    fresh: bool,
}

impl<D: DataFile> Log<D> {
    pub fn new(file: D, checked: Checked) -> Self {
        Log {
            file,
            checked,
            fresh: true,
        }
    }

    pub fn state(&self) -> State {
        self.checked.state
    }

    /// Before the first change: whatever an earlier program began has to be safe first.
    pub fn settle(&mut self, folder: &impl Folder<File = D>) -> io::Result<()> {
        if !self.fresh {
            return Ok(());
        }
        let Checked { state, before, .. } = self.checked;
        if state.groups == 1 {
            // The file is new. If whoever made it was stopped, its name may not be safe yet.
            folder.sync()?;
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

    /// Adds a group, with which the log is at `state`. It is safe when this returns.
    pub fn add(&mut self, group: &[u8], state: State) -> Result<()> {
        let before = self.checked.state;
        if let Err(e) = self.append(group) {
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

    fn append(&self, group: &[u8]) -> io::Result<()> {
        let end = self.checked.state.end;
        if self.file.size()? > end {
            self.file.set_size(end)?;
        }
        self.file.write_at(group, end)?;
        self.file.sync()
    }

    fn write_slot(&self, state: State) -> io::Result<()> {
        self.file.write_at(&state.to_bytes(), state.slot_at())?;
        self.file.sync()
    }
}
