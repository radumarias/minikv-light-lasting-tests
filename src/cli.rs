//! The commands.

use std::ffi::{OsStr, OsString};
use std::io::{self, BufWriter, ErrorKind, Read, Write};
use std::os::unix::ffi::OsStrExt;

use crate::backup::Place;
use crate::error::{Doing, Error, Result};
use crate::folder::{Folder, RealFolder};
use crate::format::{MAX_KEY, MAX_VALUE};
use crate::node::{self, run::Nodes};
use crate::repair;
use crate::store::{self, Batch, Part, Writer};

const PRINTING: &str = "printing the answer";

const USAGE: &str =
    "minikv <dir> put K V [ttl SECONDS] | swap K OLD NEW | del K | get K | scan [after KEY] [limit N] | count [PREFIX] | compact | repair | load | batch
minikv <dir> backup FOLDER
minikv <dir> node ID ADDR,ADDR,...
K has 1 to 1024 bytes, V has 0 to 1000000 bytes, SECONDS is a whole number from 1 to 1000000000.
swap puts NEW in place of OLD, but only if the value of K is OLD now.
scan lists the keys behind KEY, the first N of them, or all.
count says how many keys start with PREFIX, or how many there are.
load reads lines from stdin: put K V, put K V ttl SECONDS, del K or compact.
batch reads such lines too, but no compact, and makes all of these changes at once.
backup makes the new FOLDER, a store of its own with what is in <dir> now.
repair keeps the writes before the first damaged one, and puts the damaged file aside.
node runs one node of a group of 1 to 7. ADDR is host:port, and ID is this node's place in the list,
counted from 0.";

/// The longest right line for `load`.
pub const MAX_LINE: usize =
    "put ".len() + MAX_KEY + " ".len() + MAX_VALUE + TTL.len() + "1000000000".len();
/// Stands between a value and its seconds.
const TTL: &[u8] = b" ttl ";
const MAX_SECONDS: u64 = 1_000_000_000;
/// `load` writes this much together at most, and in a small store less: each line goes into the file, also if
/// a later one replaces it, and the file must not get much bigger than what is in the store.
const BATCH_BYTES: u64 = 8 << 20;
const SMALL_BATCH_BYTES: u64 = 512 << 10;
const BATCH_LINES: usize = 100_000;
/// More than this is refused by `batch`, which has to hold all of it in memory.
const MAX_BATCH_BYTES: u64 = 100_000_000;
const MAX_BATCH_LINES: usize = 1_000_000;

/// Runs the command of this process and gives its exit code.
pub fn main() -> u8 {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match run(&args) {
        Ok(code) => code,
        Err(e) => {
            let _ = writeln!(io::stderr(), "minikv: {e}");
            e.exit_code()
        }
    }
}

fn run(args: &[OsString]) -> Result<u8> {
    let args: Vec<&[u8]> = args.iter().map(|a| a.as_bytes()).collect();
    let [dir, command @ ..] = &args[..] else {
        return Err(Error::Usage(USAGE.into()));
    };
    if dir.is_empty() {
        return Err(Error::Usage(USAGE.into()));
    }
    let dir = OsStr::from_bytes(dir);
    let mut out = io::stdout().lock();
    match *command {
        [b"put", key, value] => {
            sizes_fit(key, value)?;
            let mut batch = Batch::default();
            batch.put(key, value, None);
            change(dir, &mut out, |writer| writer.write(&batch))
        }
        [b"put", key, value, b"ttl", seconds] => {
            sizes_fit(key, value)?;
            let mut batch = Batch::default();
            batch.put(key, value, Some(parse_seconds(seconds)?));
            change(dir, &mut out, |writer| writer.write(&batch))
        }
        [b"swap", key, old, new] => {
            sizes_fit(key, old)?;
            sizes_fit(key, new)?;
            let done = match open(dir)? {
                Some(folder) => locked(&folder, true, || store::swap(&folder, key, old, new))?,
                None => None,
            };
            let Some(number) = done else {
                print(&mut out, b"no\n")?;
                return Ok(1);
            };
            print(&mut out, format!("ok {number}\n").as_bytes())?;
            Ok(0)
        }
        [b"del", key] => {
            sizes_fit(key, b"")?;
            let mut batch = Batch::default();
            batch.del(key);
            change(dir, &mut out, |writer| writer.write(&batch))
        }
        [b"compact"] => change(dir, &mut out, |writer| writer.compact()),
        [b"repair"] => {
            let Some(folder) = open(dir)? else {
                return Err(repair::no_store());
            };
            let repaired = locked(&folder, true, || repair::repair(&folder))?;
            if let Some(what) = repaired.message {
                let _ = writeln!(io::stderr(), "minikv: {what}");
            }
            print(&mut out, format!("ok {}\n", repaired.writes).as_bytes())?;
            Ok(0)
        }
        [b"backup", target] => {
            if target.is_empty() {
                return Err(Error::Usage(USAGE.into()));
            }
            let target = OsStr::from_bytes(target);
            let nothing = || Error::Refused("there is no store in this folder to copy".into());
            if open(dir)?.is_none() {
                return Err(nothing());
            }
            // First what is quick.
            let place = Place::find(dir, target)?;
            let list = read(dir, store::list)?.flatten().ok_or_else(nothing)?;
            place.fill(&list)?;
            print(&mut out, format!("ok {}\n", list.writes()).as_bytes())?;
            Ok(0)
        }
        [b"load"] => {
            let folder = open_or_make(dir)?;
            load(&folder, &mut io::stdin().lock(), &mut out)?;
            Ok(0)
        }
        [b"batch"] => {
            // Nothing is touched before the last line is there: no folder, no lock.
            let batch = read_batch(&mut io::stdin().lock())?;
            change(dir, &mut out, |writer| writer.write(&batch))
        }
        [b"get", key] => {
            sizes_fit(key, b"")?;
            let Some(Some(mut value)) = read(dir, |folder| store::get(folder, key))? else {
                return Ok(1);
            };
            value.push(b'\n');
            print(&mut out, &value)?;
            Ok(0)
        }
        [b"scan"] => scan(dir, Part::ALL, out),
        [b"scan", b"limit", limit] => {
            let limit = parse_limit(limit)?;
            scan(dir, Part { after: None, limit }, out)
        }
        [b"scan", b"after", key] => {
            let after = Some(key);
            scan(dir, Part { after, ..Part::ALL }, out)
        }
        [b"scan", b"after", key, b"limit", limit] => {
            let (after, limit) = (Some(key), parse_limit(limit)?);
            scan(dir, Part { after, limit }, out)
        }
        [b"count"] => count(dir, b"", &mut out),
        [b"count", prefix] => count(dir, prefix, &mut out),
        [b"node", id, list] => {
            let nodes = Nodes::parse(id, list).map_err(Error::Usage)?;
            node::run::run(dir, nodes)
        }
        _ => Err(Error::Usage(USAGE.into())),
    }
}

pub fn sizes_fit(key: &[u8], value: &[u8]) -> Result<()> {
    if key.is_empty() || key.len() > MAX_KEY {
        return Err(Error::Usage(format!(
            "a key has 1 to {MAX_KEY} bytes, this one has {}",
            key.len()
        )));
    }
    if value.len() > MAX_VALUE {
        return Err(Error::Usage(format!(
            "a value has at most {MAX_VALUE} bytes, this one has {}",
            value.len()
        )));
    }
    Ok(())
}

fn parse_seconds(digits: &[u8]) -> Result<u64> {
    let number = std::str::from_utf8(digits)
        .ok()
        // A plus sign would be fine for `parse`.
        .filter(|text| text.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|text| text.parse().ok())
        .filter(|seconds| (1..=MAX_SECONDS).contains(seconds));
    number.ok_or_else(|| {
        Error::Usage(format!(
            "behind ttl there has to be a whole number of seconds from 1 to {MAX_SECONDS}, in digits"
        ))
    })
}

fn parse_limit(digits: &[u8]) -> Result<usize> {
    let is_right = digits.iter().all(u8::is_ascii_digit) && digits.iter().any(|&b| b != b'0');
    if !is_right {
        let what = "behind limit there has to be a whole number from 1 on, in digits";
        return Err(Error::Usage(what.into()));
    }
    // Nobody has more keys than fit into a number, so a bigger one means all of them.
    let number = std::str::from_utf8(digits).ok();
    Ok(number.and_then(|n| n.parse().ok()).unwrap_or(usize::MAX))
}

fn open_or_make(dir: &OsStr) -> Result<RealFolder> {
    RealFolder::open_or_make(dir).doing("opening the folder of the store")
}

/// `None` if the folder isn't there.
fn open(dir: &OsStr) -> Result<Option<RealFolder>> {
    RealFolder::open(dir).doing("opening the folder of the store")
}

/// Reads something while nobody writes. `None` if the folder isn't there. The lock is gone afterwards:
/// nobody may print while holding it, because whoever reads the output may want it too.
fn read<T>(dir: &OsStr, what: impl FnOnce(&RealFolder) -> Result<T>) -> Result<Option<T>> {
    let Some(folder) = open(dir)? else {
        return Ok(None);
    };
    locked(&folder, false, || what(&folder)).map(Some)
}

/// Does something with the lock, and only that: see [`read`].
fn locked<F: Folder, T>(folder: &F, alone: bool, what: impl FnOnce() -> Result<T>) -> Result<T> {
    folder.lock(alone).doing("waiting for the store")?;
    let done = what();
    folder.unlock().doing("waiting for the store")?;
    done
}

fn change(
    dir: &OsStr,
    out: &mut dyn Write,
    what: impl FnOnce(&mut Writer<RealFolder>) -> Result<()>,
) -> Result<u8> {
    let folder = open_or_make(dir)?;
    let writes = locked(&folder, true, || {
        let mut writer = Writer::open(&folder)?;
        what(&mut writer)?;
        Ok(writer.writes())
    })?;
    print(out, format!("ok {writes}\n").as_bytes())?;
    Ok(0)
}

fn scan(dir: &OsStr, part: Part<'_>, out: impl Write) -> Result<u8> {
    if let Some(Some(list)) = read(dir, store::list)? {
        let mut out = BufWriter::with_capacity(1 << 16, out);
        list.each(part, &mut |key, value| {
            for part in [key, b"\t", value, b"\n"] {
                out.write_all(part).doing(PRINTING)?;
            }
            Ok(())
        })?;
        out.flush().doing(PRINTING)?;
    }
    Ok(0)
}

fn count(dir: &OsStr, prefix: &[u8], out: &mut dyn Write) -> Result<u8> {
    let list = read(dir, store::list)?.flatten();
    let number = list.map_or(0, |list| list.count(prefix));
    print(out, format!("{number}\n").as_bytes())?;
    Ok(0)
}

fn print(out: &mut dyn Write, bytes: &[u8]) -> Result<()> {
    out.write_all(bytes)
        .and_then(|()| out.flush())
        .doing(PRINTING)
}

/// A line for `load`.
#[derive(Debug, PartialEq, Eq)]
pub enum Line<'a> {
    /// The key, the value, and after how many seconds it ends.
    Put(&'a [u8], &'a [u8], Option<u64>),
    Del(&'a [u8]),
    Compact,
}

pub fn parse_line(line: &[u8]) -> Result<Line<'_>> {
    // `Lines` hands over only the start of such a line, and that may look right.
    if line.len() > MAX_LINE {
        return Err(Error::Usage("it is too long".into()));
    }
    let parsed = if line == b"compact" {
        Line::Compact
    } else if let Some(key) = line.strip_prefix(b"del ") {
        if key.contains(&b' ') {
            return Err(Error::Usage("there is a space in the key of a del".into()));
        }
        sizes_fit(key, b"")?;
        Line::Del(key)
    } else if let Some(rest) = line.strip_prefix(b"put ") {
        let Some(space) = rest.iter().position(|&b| b == b' ') else {
            return Err(Error::Usage("there is no value behind the key".into()));
        };
        let (key, value) = (&rest[..space], &rest[space + 1..]);
        let (value, seconds) = split_ttl(value)?;
        sizes_fit(key, value)?;
        Line::Put(key, value, seconds)
    } else {
        return Err(Error::Usage(
            "it is none of: put K V, put K V ttl SECONDS, del K, compact".into(),
        ));
    };
    Ok(parsed)
}

/// Takes ` ttl SECONDS` off the end of a value. Digits that aren't allowed make the line wrong. Anything
/// else than digits is no time, but the end of the value.
fn split_ttl(value: &[u8]) -> Result<(&[u8], Option<u64>)> {
    let last = value.iter().rposition(|&b| b == b' ').map_or(0, |i| i + 1);
    let digits = &value[last..];
    match value[..last].strip_suffix(TTL) {
        Some(before) if !digits.is_empty() && digits.iter().all(u8::is_ascii_digit) => {
            Ok((before, Some(parse_seconds(digits)?)))
        }
        _ => Ok((value, None)),
    }
}

/// Splits the input into lines, and says when it would have to wait for more.
struct Lines<'r> {
    input: &'r mut dyn Read,
    buf: Vec<u8>,
    from: usize,
    to: usize,
    /// No line break in front of this.
    searched: usize,
    ended: bool,
    /// So many bytes came in so far.
    came: u64,
}

enum Next {
    /// A line, in this part of the buffer.
    Line(std::ops::Range<usize>),
    /// None before more is read.
    Wait,
    End,
}

impl<'r> Lines<'r> {
    fn new(input: &'r mut dyn Read) -> Self {
        Lines {
            input,
            buf: vec![0; 1 << 16],
            from: 0,
            to: 0,
            searched: 0,
            ended: false,
            came: 0,
        }
    }

    fn next(&mut self) -> Next {
        let new = &self.buf[self.searched..self.to];
        if let Some(len) = new.iter().position(|&b| b == b'\n') {
            let line = self.from..self.searched + len;
            self.from = line.end + 1;
            self.searched = self.from;
            return Next::Line(line);
        }
        self.searched = self.to;
        let rest = self.from..self.to;
        // A line that is too long is wrong already. The rest of it isn't worth waiting for.
        if rest.len() > MAX_LINE || (self.ended && !rest.is_empty()) {
            self.from = self.to;
            return Next::Line(rest);
        }
        if self.ended {
            Next::End
        } else {
            Next::Wait
        }
    }

    fn read_more(&mut self) -> Result<()> {
        self.buf.copy_within(self.from..self.to, 0);
        self.to -= self.from;
        self.searched -= self.from;
        self.from = 0;
        if self.to == self.buf.len() {
            self.buf.resize(self.buf.len() * 2, 0);
        }
        loop {
            match self.input.read(&mut self.buf[self.to..]) {
                Ok(n) => {
                    self.to += n;
                    self.came += n as u64;
                    self.ended = n == 0;
                    return Ok(());
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e).doing("reading the lines from stdin"),
            }
        }
    }
}

/// Reads all changes that belong together, until the input ends.
pub fn read_batch(input: &mut dyn Read) -> Result<Batch> {
    let too_big = |what: &str| Error::Usage(format!("{what}, so nothing was changed"));
    let mut lines = Lines::new(input);
    let mut batch = Batch::default();
    loop {
        match lines.next() {
            Next::Line(range) => {
                let number = batch.len() + 1;
                let wrong = |why| {
                    let what = format!("line {number} is wrong, so nothing was changed: {why}");
                    Error::Usage(what)
                };
                match parse_line(&lines.buf[range]).map_err(|e| wrong(e.to_string()))? {
                    Line::Put(key, value, seconds) => batch.put(key, value, seconds),
                    Line::Del(key) => batch.del(key),
                    Line::Compact => return Err(wrong("a batch can't have a compact".into())),
                }
                if batch.len() > MAX_BATCH_LINES {
                    let what = format!("a batch has at most {MAX_BATCH_LINES} lines");
                    return Err(too_big(&what));
                }
            }
            Next::Wait => {
                lines.read_more()?;
                if lines.came > MAX_BATCH_BYTES {
                    let what = format!("a batch has at most {MAX_BATCH_BYTES} bytes");
                    return Err(too_big(&what));
                }
            }
            Next::End => return Ok(batch),
        }
    }
}

/// Carries out the lines of `input`. Lines that are there already are written together, because each
/// time costs two waits for the disk; the `ok` of all of them comes before the next wait for input.
/// While it waits for input, others can use the store.
pub fn load<F: Folder>(folder: &F, input: &mut dyn Read, out: &mut dyn Write) -> Result<()> {
    let mut writer = locked(folder, true, || Writer::open(folder))?;

    let mut lines = Lines::new(input);
    let mut batch = Batch::of_lines();
    let mut number = 0u64;
    loop {
        let next = lines.next();
        let mut stop = None;
        let mut compact = false;
        match &next {
            Next::Line(range) => {
                number += 1;
                match parse_line(&lines.buf[range.clone()]) {
                    Ok(Line::Put(key, value, seconds)) => batch.put(key, value, seconds),
                    Ok(Line::Del(key)) => batch.del(key),
                    Ok(Line::Compact) => compact = true,
                    Err(e) => stop = Some(e),
                }
                let most = (writer.size() / 4).clamp(SMALL_BATCH_BYTES, BATCH_BYTES);
                let full = batch.bytes() as u64 >= most || batch.len() >= BATCH_LINES;
                if !(full || compact || stop.is_some()) {
                    continue;
                }
            }
            Next::Wait | Next::End => {}
        }

        if !batch.is_empty() {
            let numbers = locked(folder, true, || {
                writer.refresh()?;
                let first = writer.writes() + 1;
                writer.write(&batch)?;
                Ok(first..=writer.writes())
            })?;
            let answer: String = numbers.map(|n| format!("ok {n}\n")).collect();
            print(out, answer.as_bytes())?;
            batch = Batch::of_lines();
        }
        if compact {
            let writes = locked(folder, true, || {
                writer.refresh()?;
                writer.compact()?;
                Ok(writer.writes())
            })?;
            print(out, format!("ok {writes}\n").as_bytes())?;
        }
        if let Some(e) = stop {
            return Err(Error::Usage(format!(
                "line {number} is wrong, so load stopped there: {e}"
            )));
        }
        match next {
            Next::Line(_) => {}
            Next::Wait => lines.read_more()?,
            Next::End => return Ok(()),
        }
    }
}
