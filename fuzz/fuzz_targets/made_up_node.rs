//! The file of a node that no node wrote, but with right checksums, so that the checks behind them get
//! their turn. No panic, no endless loop, and one clear answer: damaged, or a file that works.
#![no_main]

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use minikv::error::Error;
use minikv::format::{head, GroupWriter, State};
use minikv::node::journal::{Entry, Journal, Promise, Update, Vote, What, FILE, NAME};
use minikv::store;
use minikv_testkit::Sim;

#[derive(Arbitrary, Debug)]
struct Who {
    me: u8,
    nodes: u8,
    sure: u8,
    id: u8,
    floor: (u8, u8),
    known: Vec<u8>,
    list: Vec<u8>,
}

#[derive(Arbitrary, Debug)]
struct Group {
    key: Option<Vec<u8>>,
    vote: u8,
    term: u8,
    settled: u8,
    first: u8,
    /// Has a start, the term, how many changes. The last number is sometimes huge.
    runs: Vec<(u8, u8, u8)>,
    huge: bool,
    who: Option<Who>,
    rest: Vec<u8>,
    changes: Vec<(u8, Option<u8>, bool)>,
}

fuzz_target!(|groups: Vec<Group>| {
    let mut file = Vec::new();
    let mut state = State::EMPTY;
    let mut states = vec![state];
    for group in &groups {
        let mut header = vec![group.vote];
        let add = |to: &mut Vec<u8>, n: u64| to.extend_from_slice(&n.to_le_bytes());
        for n in [group.term, group.settled, group.first] {
            add(&mut header, n as u64);
        }
        header.extend_from_slice(&(group.runs.len() as u32).to_le_bytes());
        for (start, term, changes) in &group.runs {
            header.push(start % 2);
            add(&mut header, *term as u64);
            add(&mut header, if start % 2 == 1 { 9 } else { 0 });
            let changes = *changes as u64;
            add(
                &mut header,
                if group.huge { changes << 53 } else { changes },
            );
        }
        if let Some(who) = &group.who {
            header.extend_from_slice(&[who.me, who.nodes, who.sure]);
            for n in [who.id, who.floor.0, who.floor.1] {
                add(&mut header, n as u64);
            }
            who.known.iter().for_each(|n| add(&mut header, *n as u64));
            header.extend_from_slice(&(who.list.len() as u32).to_le_bytes());
            header.extend_from_slice(&who.list);
        }
        header.extend_from_slice(&group.rest);
        let mut writer = GroupWriter::new(state);
        let key = group
            .key
            .as_deref()
            .filter(|key| (1..=1024).contains(&key.len()));
        writer.change(key.unwrap_or(b"header"), Some(&header), None);
        for (key, value, until) in &group.changes {
            let value = value.map(|value| [value]);
            let until = until.then_some(5);
            writer.change(&[*key], value.as_ref().map(|v| &v[..]), until);
        }
        let writes = state.writes + 1 + group.changes.len() as u64;
        writer.end(state.groups + 1, writes);
        file.extend_from_slice(&writer.bytes);
        state = writer.state(state.groups + 1, writes);
        states.push(state);
    }
    if groups.is_empty() {
        return;
    }
    let mut bytes = head(NAME, State::EMPTY, states[1]);
    for state in &states[states.len() - 2..] {
        bytes[state.slot_at() as usize..][..40].copy_from_slice(&state.to_bytes());
    }
    bytes.extend(file);

    let sim = Sim::default();
    sim.put(FILE, bytes);
    let mut journal = match Journal::open(sim.clone(), || unreachable!()) {
        Ok(journal) => journal,
        Err(Error::DamagedNode(_)) => return,
        Err(e) => panic!("{e}"),
    };
    let last = journal.last().index;
    let mut entries = journal.entries(1, usize::MAX).unwrap();
    assert_eq!(entries.len() as u64, last);
    let term = journal.promise().term + 1;
    let start = Entry {
        term,
        what: What::Start(3),
    };
    let put = Entry {
        term,
        what: What::Put(b"k".to_vec(), b"v".to_vec(), None),
    };
    let new = [start, put];
    let promise = Promise {
        term,
        vote: Vote::Free,
    };
    journal
        .write(Update {
            who: None,
            promise: Some(promise),
            entries: Some((last + 1, &new)),
        })
        .unwrap();
    entries.extend(new);
    journal.settle(last + 2);
    journal.write(Update::default()).unwrap();
    let pairs = journal.pairs().unwrap();
    assert_eq!(pairs[&b"k"[..]], b"v");
    let journal = Journal::open(sim.clone(), || unreachable!()).unwrap();
    assert_eq!(journal.entries(1, usize::MAX).unwrap(), entries);
    assert_eq!(journal.pairs().unwrap(), pairs);
    assert_eq!(store::get(&sim, b"k").unwrap(), Some(b"v".to_vec()));
});
