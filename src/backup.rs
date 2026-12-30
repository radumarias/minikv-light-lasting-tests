//! A copy of a store, in a new folder of its own.
//!
//! It is written into a folder with another name beside the place where it belongs. That folder gets its real
//! name in one step, when everything in it is whole and safe. So whoever finds something under the real name
//! finds a whole copy. The other folder has the note of a store from the start. As long as the data file isn't
//! there too, each command says that it is missing.
//!
//! Nobody has to wait while the copy is written: what was read under the lock points at bytes that never
//! change any more. See [`Listing`].

use std::ffi::OsStr;
use std::fs::{self, DirBuilder, File, Permissions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{fchown, DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::error::{Doing, Error, Result};
use crate::folder::RealFolder;
use crate::store::{Listing, DATA, NEW_DATA, NOTE};

const DOING: &str = "making the copy, so there is none";

/// Where a copy goes: there is nothing under this name yet.
pub struct Place {
    /// The folder of the store.
    from: PathBuf,
    /// The folder in which the new one will be.
    parent: PathBuf,
    target: PathBuf,
}

impl Place {
    /// Looks whether a copy of the store in `from` may go there. Makes nothing.
    pub fn find(from: &OsStr, target: &OsStr) -> Result<Place> {
        let refused = |why: &str| {
            let target = target.display();
            Error::Refused(format!("{target} {why}, so no copy was made"))
        };
        let path = Path::new(target);
        let from = fs::canonicalize(from).doing(DOING)?;
        let (Some(name), Some(parent)) = (path.file_name(), path.parent()) else {
            return Err(refused("can't be the name of a new folder"));
        };
        let parent = match parent.as_os_str().is_empty() {
            true => Path::new("."),
            false => parent,
        };
        let parent = match fs::canonicalize(parent) {
            Err(e) if e.kind() == ErrorKind::NotFound => {
                return Err(refused("would be in a folder that isn't there"));
            }
            parent => parent.doing(DOING)?,
        };
        let target = parent.join(name);
        if is_there(&target).doing(DOING)? {
            return Err(refused("is there already"));
        }
        if parent.starts_with(&from) {
            return Err(refused("would be in the folder of the store itself"));
        }
        Ok(Place {
            from,
            parent,
            target,
        })
    }

    /// Writes the copy. When this returns, it is there and safe.
    pub fn fill(self, list: &Listing<File>) -> Result<()> {
        let unfinished = self.make_unfinished().doing(DOING)?;
        if let Err(e) = self.fill_and_name(list, &unfinished) {
            discard(&unfinished);
            return Err(e);
        }
        RealFolder::open(self.target.as_os_str())
            .and_then(|folder| folder.ok_or(ErrorKind::NotFound)?.sync_above())
            .doing("the copy is there, but it is not sure that it is safe on the disk")
    }

    /// A new folder that nobody else can look into.
    fn make_unfinished(&self) -> io::Result<PathBuf> {
        let mut number = 1;
        loop {
            // Its length doesn't depend on the real name, which may be as long as a name can be.
            let path = self.parent.join(format!("minikv-unfinished-{number}"));
            match DirBuilder::new().mode(0o700).create(&path) {
                Err(e) if e.kind() == ErrorKind::AlreadyExists => number += 1,
                made => return made.map(|()| path),
            }
        }
    }

    fn fill_and_name(&self, list: &Listing<File>, unfinished: &Path) -> Result<()> {
        let folder = RealFolder::open(unfinished.as_os_str())
            .and_then(|folder| folder.ok_or_else(|| ErrorKind::NotFound.into()))
            .doing(DOING)?;
        list.write_copy(&folder)?;
        self.name(list, unfinished).doing(DOING)
    }

    fn name(&self, list: &Listing<File>, unfinished: &Path) -> io::Result<()> {
        let (folder, data) = (File::open(unfinished)?, File::open(unfinished.join(DATA))?);
        // On a disk that knows no rights, or not these, the copy stays closed as far as that is possible.
        let _ = self.give_rights(list.file(), &data, &folder);
        data.sync_all()?;
        folder.sync_all()?;
        // An empty folder would be replaced without a word.
        if is_there(&self.target)? {
            return Err(ErrorKind::AlreadyExists.into());
        }
        fs::rename(unfinished, &self.target)
    }

    /// Whoever can read the store can read the copy, as far as the system allows that, and nobody else.
    fn give_rights(&self, from_data: &File, data: &File, folder: &File) -> io::Result<()> {
        let from = fs::metadata(&self.from)?;
        let reach = who_gets_to(&self.from, from.gid())?;
        // The folder comes last: until then nobody else can look in.
        for (old, new, owner) in [(from_data.metadata()?, data, 0o600), (from, folder, 0o700)] {
            let (uid, gid) = (Some(old.uid()), Some(old.gid()));
            let _ = fchown(new, uid, gid).or_else(|_| fchown(new, None, gid));
            let same_group = new.metadata()?.gid() == old.gid();
            let mode = rights(old.mode(), same_group, reach) | owner;
            new.set_permissions(Permissions::from_mode(mode))?;
        }
        Ok(())
    }
}

/// Is anything there, also a link that leads nowhere?
fn is_there(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Can this group and all others get to the folder at all, through those above it?
fn who_gets_to(folder: &Path, group: u32) -> io::Result<(bool, bool)> {
    let (mut group_can, mut others_can) = (true, true);
    for above in folder.ancestors().skip(1) {
        let above = fs::metadata(above)?;
        let others = above.mode() & 0o001 != 0;
        others_can &= others;
        group_can &= if above.gid() == group {
            above.mode() & 0o010 != 0
        } else {
            others
        };
    }
    Ok((group_can, others_can))
}

/// These rights without those that would let more people in.
fn rights(mode: u32, same_group: bool, (group_can, others_can): (bool, bool)) -> u32 {
    let mut mode = mode & 0o777;
    if !group_can {
        mode &= !0o070;
    }
    if !others_can {
        mode &= !0o007;
    }
    if !same_group {
        // The old group are others now. They get no more than they had.
        mode &= 0o700 | (mode >> 3 & 0o007);
    }
    mode
}

/// Takes away what this program made there, and nothing else.
fn discard(unfinished: &Path) {
    for name in [NEW_DATA, DATA, NOTE] {
        let _ = fs::remove_file(unfinished.join(name));
    }
    let _ = fs::remove_dir(unfinished);
}

#[cfg(test)]
mod tests {
    use super::rights;

    #[test]
    fn nobody_gets_more() {
        let all = (true, true);
        assert_eq!(rights(0o100664, true, all), 0o664);
        // Another group is there now: nobody in it had the rights of the old one, and the old one gets no
        // more than it had.
        assert_eq!(rights(0o664, false, all), 0o604);
        assert_eq!(rights(0o660, false, all), 0o600);
        assert_eq!(rights(0o604, false, all), 0o600);
        assert_eq!(rights(0o755, false, all), 0o705);
        // Not all of them got to the store.
        assert_eq!(rights(0o755, true, (true, false)), 0o750);
        assert_eq!(rights(0o755, true, (false, true)), 0o705);
        assert_eq!(rights(0o755, true, (false, false)), 0o700);
        assert_eq!(rights(0o755, false, (false, true)), 0o700);
    }
}
