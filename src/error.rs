use std::fmt;
use std::io;

#[derive(Debug)]
pub enum Error {
    /// The command, or a line for `load`, isn't one we know. Exit code 2.
    Usage(String),
    /// What is in the folder isn't what was stored there. Exit code 3.
    Damaged(String),
    /// The data file is gone, so there is nothing to repair. Exit code 3.
    Lost(String),
    /// The same as damaged for the folder of a node, which has to be mended in another way. Exit code 3.
    DamagedNode(String),
    /// This can't be done with this folder, or not now. Exit code 3.
    Refused(String),
    /// The disk, the input or the output fails. Exit code 3.
    Io(String, io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn exit_code(&self) -> u8 {
        match self {
            Error::Usage(_) => 2,
            _ => 3,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Usage(what) => write!(f, "{what}"),
            Error::Damaged(what) => write!(
                f,
                "the store is damaged: {what}. Nothing was changed. The command repair keeps the writes before \
                 the damage, or put back a backup of the folder"
            ),
            Error::Lost(what) => {
                write!(f, "the store is damaged: {what}. Put back a backup of the folder")
            }
            Error::DamagedNode(what) => write!(
                f,
                "the files of this node are damaged: {what}. Nothing was changed. While all the other \
                 nodes of its group run, start it again with an empty folder: it gets everything from them"
            ),
            Error::Refused(what) => write!(f, "{what}"),
            Error::Io(doing, e) => write!(f, "{doing}: {e}"),
        }
    }
}

/// `file.sync().doing("saving")?`
pub trait Doing<T> {
    fn doing(self, what: &str) -> Result<T>;
}

impl<T> Doing<T> for io::Result<T> {
    fn doing(self, what: &str) -> Result<T> {
        self.map_err(|e| Error::Io(what.to_string(), e))
    }
}
