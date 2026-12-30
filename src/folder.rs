//! What the store needs from the disk and the clock, and the real thing.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{fchown, FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::format::Time;

/// The folder of a store. Names are plain file names in it.
pub trait Folder {
    type File: DataFile;

    /// Waits until nobody else works on the store. Readers can share it.
    fn lock(&self, alone: bool) -> io::Result<()>;
    fn unlock(&self) -> io::Result<()>;
    /// `None` if there is no such file.
    fn open(&self, name: &str, write: bool) -> io::Result<Option<Self::File>>;
    fn exists(&self, name: &str) -> io::Result<bool>;
    /// A new empty file, in place of an older one. It gets the owner and the rights of `like`.
    fn create(&self, name: &str, like: Option<&Self::File>) -> io::Result<Self::File>;
    /// Can everybody who could use `old` use `new` as well, as far as we can tell?
    fn same_access(&self, old: &Self::File, new: &Self::File) -> io::Result<bool>;
    fn rename(&self, from: &str, to: &str) -> io::Result<()>;
    /// The same file gets a second name. Fails if that name is there already, and on some disks always.
    fn link(&self, from: &str, to: &str) -> io::Result<()>;
    fn remove(&self, name: &str) -> io::Result<()>;
    /// Is `file` still the one with this name?
    fn is_current(&self, name: &str, file: &Self::File) -> io::Result<bool>;
    /// The names in the folder are safe after this.
    fn sync(&self) -> io::Result<()>;
    /// The folder itself, and those above it, are safe after this.
    fn sync_parents(&self) -> io::Result<()>;
    /// Makes sure that no node starts to work with this file before `unshare`. No if one does already.
    fn share(&self, file: &Self::File) -> io::Result<bool>;
    fn unshare(&self, file: &Self::File) -> io::Result<()>;
    /// What the computer's clock says. Somebody may set it, back too.
    fn now(&self) -> Time;
    /// A data file up to this size is never too big. (The tests set it lower.)
    fn small_file(&self) -> u64 {
        1_000_000
    }
}

pub trait DataFile {
    fn size(&self) -> io::Result<u64>;
    /// Fills `buf` as far as the file goes, and says how far that was.
    fn read_at(&self, buf: &mut [u8], at: u64) -> io::Result<usize>;
    fn write_at(&self, bytes: &[u8], at: u64) -> io::Result<()>;
    fn set_size(&self, size: u64) -> io::Result<()>;
    /// What was written is safe after this.
    fn sync(&self) -> io::Result<()>;
}

pub struct RealFolder {
    path: PathBuf,
    /// The folder itself, opened. The lock is on it, so readers need no right to write.
    handle: File,
}

impl RealFolder {
    /// `None` if the folder isn't there.
    pub fn open(path: &OsStr) -> io::Result<Option<RealFolder>> {
        match File::open(path) {
            Ok(handle) if handle.metadata()?.is_dir() => Ok(Some(RealFolder {
                path: path.into(),
                handle,
            })),
            Ok(_) => Err(ErrorKind::NotADirectory.into()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn open_or_make(path: &OsStr) -> io::Result<RealFolder> {
        fs::create_dir_all(path)?;
        RealFolder::open(path)?.ok_or_else(|| ErrorKind::NotFound.into())
    }

    /// The folder itself, and those above it, are safe after this.
    pub fn sync_above(&self) -> io::Result<()> {
        let full = self.path.canonicalize()?;
        for above in full.ancestors().skip(1) {
            sync_if_possible(above)?;
        }
        Ok(())
    }

    /// The file with this name, if it is there, locked for one node as long as it stays open. Waits a
    /// little for somebody who has it now, like a node that is just being stopped.
    pub fn hold(&self, name: &str) -> io::Result<Option<File>> {
        let Some(file) = Folder::open(self, name, false)? else {
            return Ok(None);
        };
        let start = Instant::now();
        while !free(file.try_lock())? {
            if start.elapsed() > Duration::from_secs(5) {
                return Err(ErrorKind::ResourceBusy.into());
            }
            sleep(Duration::from_millis(20));
        }
        Ok(Some(file))
    }
}

/// Did it get the lock?
fn free(tried: Result<(), TryLockError>) -> io::Result<bool> {
    match tried {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

fn same_file(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

impl Folder for RealFolder {
    type File = File;

    fn lock(&self, alone: bool) -> io::Result<()> {
        if alone {
            self.handle.lock()?;
        } else {
            self.handle.lock_shared()?;
        }
        // Our lock is worth nothing if somebody put another folder in this place meanwhile.
        if !same_file(&fs::metadata(&self.path)?, &self.handle.metadata()?) {
            return Err(io::Error::other("the folder was replaced by another one"));
        }
        Ok(())
    }

    fn unlock(&self) -> io::Result<()> {
        self.handle.unlock()
    }

    fn open(&self, name: &str, write: bool) -> io::Result<Option<File>> {
        match OpenOptions::new()
            .read(true)
            .write(write)
            .open(self.path.join(name))
        {
            Ok(file) => Ok(Some(file)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn exists(&self, name: &str) -> io::Result<bool> {
        self.path.join(name).try_exists()
    }

    fn create(&self, name: &str, like: Option<&File>) -> io::Result<File> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(true);
        let path = self.path.join(name);
        let Some(like) = like else {
            return options.open(path);
        };
        // Nobody else may look in before the rights are set.
        let file = options.mode(0o600).open(path)?;
        let (old, new) = (like.metadata()?, file.metadata()?);
        if (old.uid(), old.gid()) != (new.uid(), new.gid()) {
            // Only root may give files away. Others can at least leave it to the group they share.
            let _ = fchown(&file, Some(old.uid()), Some(old.gid()))
                .or_else(|_| fchown(&file, None, Some(old.gid())));
        }
        file.set_permissions(old.permissions())?;
        Ok(file)
    }

    fn same_access(&self, old: &File, new: &File) -> io::Result<bool> {
        let (old, new) = (old.metadata()?, new.metadata()?);
        let (owner, group) = (old.mode() >> 6 & 7, old.mode() >> 3 & 7);
        // Another owner is no harm if the old one may do the same through the group.
        Ok(old.gid() == new.gid() && (old.uid() == new.uid() || owner & !group == 0))
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        fs::rename(self.path.join(from), self.path.join(to))
    }

    fn link(&self, from: &str, to: &str) -> io::Result<()> {
        fs::hard_link(self.path.join(from), self.path.join(to))
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        fs::remove_file(self.path.join(name))
    }

    fn is_current(&self, name: &str, file: &File) -> io::Result<bool> {
        match fs::metadata(self.path.join(name)) {
            Ok(there) => Ok(same_file(&there, &file.metadata()?)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn sync(&self) -> io::Result<()> {
        self.handle.sync_all()
    }

    fn sync_parents(&self) -> io::Result<()> {
        self.sync_above()
    }

    fn share(&self, file: &File) -> io::Result<bool> {
        free(file.try_lock_shared())
    }

    fn unshare(&self, file: &File) -> io::Result<()> {
        file.unlock()
    }

    fn now(&self) -> Time {
        let since_1970 = SystemTime::now().duration_since(UNIX_EPOCH);
        since_1970.map_or(0, |d| d.as_millis() as Time)
    }
}

/// We may not open every folder above ours, and not every one can be synced. We made none of those.
fn sync_if_possible(folder: &Path) -> io::Result<()> {
    match File::open(folder).and_then(|f| f.sync_all()) {
        Err(e)
            if !matches!(
                e.kind(),
                ErrorKind::PermissionDenied
                    | ErrorKind::InvalidInput
                    | ErrorKind::ReadOnlyFilesystem
                    | ErrorKind::Unsupported
            ) =>
        {
            Err(e)
        }
        _ => Ok(()),
    }
}

impl DataFile for File {
    fn size(&self) -> io::Result<u64> {
        Ok(self.metadata()?.len())
    }

    fn read_at(&self, buf: &mut [u8], at: u64) -> io::Result<usize> {
        let mut done = 0;
        while done < buf.len() {
            match FileExt::read_at(self, &mut buf[done..], at + done as u64) {
                Ok(0) => break,
                Ok(n) => done += n,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(done)
    }

    fn write_at(&self, bytes: &[u8], at: u64) -> io::Result<()> {
        self.write_all_at(bytes, at)
    }

    fn set_size(&self, size: u64) -> io::Result<()> {
        self.set_len(size)
    }

    fn sync(&self) -> io::Result<()> {
        self.sync_data()
    }
}
