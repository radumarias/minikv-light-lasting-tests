//! A small program that keeps keys and values on disk. `INTERFACE.md` says how it is used.
//!
//! * [`format`]: the bytes of the data file, and how they are checked
//! * [`store`]: what is written when, so that an `ok` holds
//! * [`folder`]: the few things the store needs from the disk (the tests put a simulated one there)
//! * [`log`]: how a group is added to it
//! * [`repair`]: how a damaged store works again
//! * [`backup`]: how a store is copied
//! * [`node`]: the same store on several computers
//! * [`cli`]: the commands

pub mod backup;
pub mod cli;
pub mod crc;
pub mod error;
pub mod folder;
pub mod format;
pub mod log;
pub mod node;
pub mod repair;
pub mod store;
