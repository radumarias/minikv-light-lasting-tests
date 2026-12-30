//! Changes to the bytes of a file that nobody should make.

use arbitrary::Arbitrary;

#[derive(Arbitrary, Debug)]
pub enum Harm {
    /// Counted from the start, or in one of the four parts of the file.
    Byte {
        part: u8,
        at: u16,
        xor: u8,
    },
    Cut(u16),
    Copy {
        from: u16,
        to: u16,
        len: u8,
    },
    Remove {
        at: u16,
        len: u8,
    },
    Insert {
        at: u16,
        bytes: Vec<u8>,
    },
}

impl Harm {
    pub fn apply(&self, bytes: &mut Vec<u8>) {
        let place = |at: u16| at as usize % (bytes.len() + 1);
        match *self {
            Harm::Byte { part, at, xor } => {
                let from = part as usize % 4 * 4096;
                let room = if part % 4 == 3 {
                    bytes.len().saturating_sub(from)
                } else {
                    48
                };
                if let Some(byte) = bytes.get_mut(from + at as usize % room.max(1)) {
                    *byte ^= xor;
                }
            }
            Harm::Cut(at) => bytes.truncate(place(at)),
            Harm::Copy { from, to, len } => {
                let (from, to) = (place(from), place(to));
                let len = (len as usize).min(bytes.len() - from.max(to));
                bytes.copy_within(from..from + len, to);
            }
            Harm::Remove { at, len } => {
                let at = place(at);
                let to = (at + len as usize).min(bytes.len());
                bytes.drain(at..to);
            }
            Harm::Insert { at, bytes: ref new } => {
                let at = place(at);
                bytes.splice(at..at, new.iter().copied());
            }
        }
    }
}
