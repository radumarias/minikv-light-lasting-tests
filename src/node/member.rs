//! What one node of a group does with what it hears. It has no threads, no clock and no network: whoever
//! calls it says what time it is, and carries out what [`Member::take_out`] hands over.
//!
//! # The method
//!
//! It is Raft, with its usual rules. Each term has one leader at most, because each node votes only once
//! in a term, and for nobody whose list ends before its own. An entry is settled when more than half of
//! the nodes have it on their disks and it is from the leader's own term. So every later leader has it.
//! Before a node asks for votes, it asks in a trial whether it would get them, so that a node that was
//! away doesn't disturb the others.
//!
//! # When a `get` is answered
//!
//! The leader answers it after it has asked the others once more whether it still is the leader, and more
//! than half said yes. So it can't be one that was replaced meanwhile and doesn't know the newest writes.
//! And it waits until everything is settled that was in its list when the `get` came. Otherwise somebody who
//! got `retry` for a write and looks with `get` whether it was done could see the old value, and the write
//! would be done all the same a moment later.
//!
//! Another node that passed the `get` on hears only how far the list was settled then. As soon as its own
//! list is settled that far, it answers from its own disk. So big values don't go over the network for
//! every `get`. If that takes too long, because it was away, it says `retry`.
//!
//! # Who wins a `swap`
//!
//! The leader looks at the value of the key when it puts the line into its list. What counts is the end of
//! the list, also if that isn't settled yet: whatever the leader puts in now comes right behind it, so
//! nobody can get in between. If the value is right, an ordinary `put` goes into the list, and the other nodes
//! needn't know more. If not, nothing does. The answer `no` then waits until everything is settled that was in
//! the list, because the write that made it a `no` could still get lost. And like a `get` it waits until more
//! than half of the nodes have said that this is still the leader.
//!
//! # When a key ends
//!
//! A `put` with a time gets its end from the clock of the leader, when it comes into the list. From then on it
//! is the same end for all nodes. But their clocks aren't the same, so none of them may just say that a key
//! has ended: another one could still give its value later. Only the leader looks at its clock, and when a key
//! has ended by that, it puts a `del` into the list. So a key ends at one place in the list, for everybody and
//! for ever, whoever leads later and whatever the clocks say.
//!
//! The leader does so before it answers: when a `get` or a `swap` asks for a key that has ended, the `del` comes
//! into the list first, and the answer waits for it like for any other write in front of it. Besides that, it
//! goes through all keys all the time, a few at a time, so that those that nobody asks for don't fill the memory.
//!
//! # When there is more to do than can be done
//!
//! A `retry` in such a moment would only make more work, because the client asks again. So a line waits as
//! long as there is a leader that gets on. The leader puts only so much into its list at once, and takes
//! the rest in turns, small lines first. New entries go to the others before the leader writes them to its
//! own disk, so both happen at the same time. More than half of the nodes can be without the leader.
//!
//! # When a disk is slow
//!
//! A follower writes what the leader sent at the end of a round, after everything else it has to say. If the
//! leader's disk needs very long for a round, and more than half of the nodes are quicker without it, it
//! tells one of them to take over. A line that came in meanwhile at the slow node gets `retry`, because the
//! others are quicker. If the slow node is needed, everything waits for it: a candidate too, as long as the
//! node says that it is at work.
//!
//! # No write comes late
//!
//! A write that got `retry` may happen, but not after a later one: otherwise an old value could come back
//! long after the script asked again. In the leader's list it has its place already. On the way to the
//! leader it is only good for this term, and only if it gets there within a short time by the leader's
//! clock. The `retry` comes when that time is over. The leader takes all lines in the order in which they
//! came.
//!
//! # A node with an empty folder
//!
//! It may have promised something and forgotten it. The others remember which nodes they heard of, and
//! by which [`id`](super::journal::Who::id). A new folder means a new id. So a node first asks what they
//! know of it:
//!
//! * Nobody knows it by another id: it is new. It asks all of them, but if some don't answer for a while,
//!   enough for more than half are enough.
//! * Somebody does: it has lost its folder. Then it needs an answer of all the others, and they must take
//!   part themselves. Whatever it had promised, one of them knows of it: a leader or candidate that it
//!   voted for has that term, and an entry that is settled with its help is on the disk of another one.
//!   So it takes the highest term and votes for nobody any more in it, and never for anybody whose list
//!   ends before the newest one of theirs.

use std::collections::{BTreeMap, HashMap, VecDeque};

use crate::error::{Error, Result};
use crate::folder::Folder;
use crate::format::Time;
use crate::node::journal::{Entry, Journal, Pos, Promise, Update, Vote, What, Who};
use crate::node::message::{Answer, Body, Message, Op, Reply, Sent};

/// Milliseconds since some moment. It never goes back.
pub type Clock = u64;

/// The leader says so often that it is there.
const BEAT: Clock = 200;
/// Without a leader for this long, and up to as long again, a node wants to be the leader.
const PATIENCE: Clock = 1000;
/// A node that heard its leader within this time helps nobody else to become it.
const LOYAL: Clock = 800;
/// A leader that hears less than half of the others for so long is none any more.
const ALONE: Clock = 2500;
/// A line waits this long for a leader.
const HOLD: Clock = 1500;
/// The leader takes what another node passes on only for this long. Whoever passed it on waits a bit
/// longer, in case the two clocks don't run at the same speed.
const FORWARD: Clock = 3500;
const FORWARD_IS_OVER: Clock = 4300;
/// A write that the leader has, but that isn't settled after so long, gets `retry`, if nothing else was
/// settled either for a while.
const WRITE: Clock = 7000;
const STANDSTILL: Clock = 3000;
/// No line waits longer than this, whatever goes on.
pub const LONGEST: Clock = 30_000;
/// If entries that were sent to another node got no answer for so long, they are lost.
const LOST: Clock = 5000;
/// A leader whose disk takes so long for one round gives its place to another node that was quicker. What
/// the others pass on would be too old when it looks at it, so this has to be less than `FORWARD`.
const SLOW: Clock = 3000;
/// And then it doesn't want it back for a while.
const AWAY: Clock = 5000;
/// A candidate waits at most for so long for a vote of a node that is at work.
const VOTE: Clock = 8000;
/// A new leader is there for so long: then there is no answer any more from the one before.
const SETTLED_IN: Clock = 500;
const HELLO: Clock = 300;
/// A new node waits so long for an answer of all the others, once it has enough of them.
const ALL: Clock = 4000;
/// So long after something became settled, the disk says so too.
const SAVE: Clock = 1000;
/// Without a leader for so long, it is worth a message.
const SILENCE: Clock = 5000;
/// The leader looks at so many keys at least, one beat after the other, to find those that have ended.
const LOOK: usize = 1000;
/// And takes away about so many bytes of keys at once.
const ENDS: usize = 256 << 10;
/// About so many bytes of values are read for one answer.
const ANSWER_BYTES: usize = 512 << 10;
/// About how much is done at once. (The tests set all of it lower.)
#[derive(Clone, Copy)]
pub struct Limits {
    /// So many bytes are sent to another node at once.
    pub append: usize,
    /// So many are in the leader's list that aren't settled yet.
    pub unsettled: usize,
    /// Lines with more bytes than this wait for their turn.
    pub big: usize,
    /// So many bytes of big lines are passed on to the leader at once.
    pub forward: usize,
    /// For the next `swap`, the leader remembers so many keys more than it has to.
    pub keys: usize,
}

const LIMITS: Limits = Limits {
    append: 512 << 10,
    unsettled: 2 << 20,
    big: 16 << 10,
    forward: 1 << 20,
    keys: 1000,
};

#[derive(Debug)]
pub enum Out {
    Send(usize, Message),
    /// To what was asked with this number.
    Answer(u64, Reply),
    /// For the person who runs the node.
    Say(String),
}

/// Who gets the answer.
#[derive(Clone, Copy)]
enum Asker {
    Here(u64),
    Node { node: usize, number: u64 },
}

/// Lines of a client: only writes, or only `get`s.
struct Ask {
    asker: Asker,
    ops: Vec<Op>,
    since: Clock,
    /// Too late after this, by our clock.
    until: Clock,
}

impl Ask {
    fn bytes(&self) -> usize {
        self.ops.iter().map(Op::bytes).sum()
    }
}

struct Forwarded {
    ask: Ask,
    sent: Clock,
    term: u64,
    to: usize,
    /// There may be no answer any more: the leader is another one, or the way was broken.
    gone: bool,
}

struct Welcomed {
    my_id: u64,
    sure: bool,
    group: u64,
    term: u64,
    last: Pos,
}

/// From the leader, for our list.
struct Append {
    from: usize,
    term: u64,
    beat: u64,
    before: Pos,
    settled: u64,
    /// `None` if something is missing that this node should have itself.
    entries: Option<Vec<Entry>>,
}

enum Role {
    Follower,
    Candidate {
        trial: bool,
        /// `None`: no answer yet.
        yes: Vec<Option<bool>>,
        since: Clock,
    },
    Leader(Box<Lead>),
}

struct Lead {
    /// The number of its first entry.
    start: u64,
    /// Counts the times it asked whether it is still the leader.
    beat: u64,
    beat_at: Clock,
    beat_now: bool,
    others: Vec<Other>,
    /// Not in the list yet: small ones, and the big ones of each node.
    small: VecDeque<Ask>,
    big: Vec<VecDeque<Ask>>,
    turn: usize,
    /// In the list, but not on the disk yet.
    unsaved: Vec<Entry>,
    /// The newest entry of each key, as far as it isn't settled. `None` as long as nobody had to know that:
    /// no `swap` came, and no entry that isn't settled had an end.
    newest: Option<HashMap<Vec<u8>, u64>>,
    /// In the list, but not settled. Or a `no` that isn't sure yet.
    writes: VecDeque<Unsettled>,
    unsettled_bytes: usize,
    /// The last time that something was settled, or that there was nothing to settle.
    got_on: Clock,
    reads: Vec<Read>,
    /// It goes on from this key to look for those that have ended, at this time, and only when everything up
    /// to this entry is settled.
    look_from: Vec<u8>,
    look_at: Clock,
    look_behind: u64,
}

/// The leader can answer it when more than half of the others have answered to this beat.
struct Read {
    ask: Ask,
    beat: u64,
    /// And when everything is settled that was in the list then. `None` if that isn't known yet.
    index: Option<u64>,
}

struct Unsettled {
    asker: Asker,
    since: Clock,
    /// Its entries. If there are none, `last` is the one in front of them.
    first: u64,
    last: u64,
    bytes: usize,
    /// Which of its lines, counted from 0, changed nothing and have no entry.
    no: Vec<u32>,
    /// If there are any: they wait for the answers to this beat.
    beat: u64,
}

impl Unsettled {
    /// Which of its lines made this entry?
    fn line_of(&self, index: u64) -> u32 {
        let line = (index - self.first) as u32;
        self.no
            .iter()
            .fold(line, |line, no| line + (*no <= line) as u32)
    }
}

impl Lead {
    /// From now on, `newest` is kept.
    fn know_newest<F: Folder>(&mut self, journal: &Journal<F>) -> &HashMap<Vec<u8>, u64> {
        self.newest.get_or_insert_with(|| {
            let unsaved = (journal.last().index + 1..).zip(&self.unsaved);
            let unsaved = unsaved.filter_map(|(index, entry)| Some((index, entry.what.key()?)));
            let all = journal.unsettled_keys().chain(unsaved);
            all.map(|(index, key)| (key.to_vec(), index)).collect()
        })
    }

    /// The newest entry of the key if it isn't settled, and if it isn't in the journal yet, what it says.
    fn newest<F: Folder>(&self, journal: &Journal<F>, key: &[u8]) -> (Option<u64>, Option<&What>) {
        let index = self
            .newest
            .as_ref()
            .and_then(|newest| newest.get(key))
            .copied();
        let unsaved = index.and_then(|index| index.checked_sub(journal.last().index + 1));
        (
            index,
            unsaved.map(|place| &self.unsaved[place as usize].what),
        )
    }

    /// Is this the value of the key at the end of the list?
    fn is_value<F: Folder>(
        &mut self,
        journal: &Journal<F>,
        key: &[u8],
        value: &[u8],
    ) -> Result<bool> {
        self.know_newest(journal);
        match self.newest(journal, key) {
            (_, Some(What::Put(_, there, _))) => Ok(there == value),
            (_, Some(_)) => Ok(false),
            (index, None) => journal.is_value(key, index, value),
        }
    }

    /// If the key is there at the end of the list, but its time is over, a `del` comes behind it.
    fn end_if_over<F: Folder>(&mut self, journal: &Journal<F>, term: u64, key: &[u8], now: Time) {
        let is_over = |until: Option<Time>| until.is_some_and(|until| now >= until);
        if self.newest.is_none() {
            // Then no entry that isn't settled has an end.
            if !is_over(journal.until(key, None)) {
                return;
            }
            self.know_newest(journal);
        }
        let until = match self.newest(journal, key) {
            (_, Some(What::Put(_, _, until))) => *until,
            (_, Some(_)) => None,
            (index, None) => journal.until(key, index),
        };
        if is_over(until) {
            let what = What::Del(key.to_vec());
            self.add(self.end(journal) + 1, Entry { term, what });
        }
    }

    /// The number of the last entry in the list.
    fn end<F: Folder>(&self, journal: &Journal<F>) -> u64 {
        journal.last().index + self.unsaved.len() as u64
    }

    /// Goes on looking for keys that have ended. It gets around in 10 seconds, or later if there is much to do.
    fn look_for_ends<F: Folder>(
        &mut self,
        journal: &Journal<F>,
        term: u64,
        clock: Clock,
        now: Time,
    ) {
        if clock < self.look_at || journal.settled() < self.look_behind {
            return;
        }
        self.look_at = clock + BEAT;
        let look = (journal.keys() / 50).clamp(LOOK, 20 * LOOK);
        let (ended, next) = journal.ended(&self.look_from, look, ENDS, now);
        self.look_from = next;
        for key in &ended {
            self.end_if_over(journal, term, key, now);
        }
        if !ended.is_empty() {
            self.look_behind = self.end(journal);
        }
    }

    /// Keys whose newest entry is settled needn't be known any more. `more`: so many of them are no harm.
    fn forget_settled(&mut self, settled: u64, end: u64, more: usize) {
        if let Some(newest) = &mut self.newest {
            if newest.len() > more + 2 * (end - settled) as usize {
                newest.retain(|_, index| *index > settled);
                newest.shrink_to(2 * newest.len());
            }
        }
    }

    /// Puts it at the end of the list, which is entry `index` then.
    fn add(&mut self, index: u64, entry: Entry) {
        if let (Some(newest), Some(key)) = (&mut self.newest, entry.what.key()) {
            match newest.get_mut(key) {
                Some(newest) => *newest = index,
                None => drop(newest.insert(key.to_vec(), index)),
            }
        }
        self.unsaved.push(entry);
    }
}

/// What a leader knows of another node.
#[derive(Clone, Default)]
struct Other {
    /// Its list is like ours up to here.
    same: u64,
    /// The next entry to send.
    next: u64,
    /// Entries are on their way since then.
    sent: Option<Clock>,
    /// It doesn't know that its list is like ours, so it has to hear that even if there is nothing new.
    doubts: bool,
    /// The number of the beat when it answered the last time to entries.
    answered: u64,
    beat: u64,
    heard: Clock,
    /// It didn't have what it had passed on.
    whole: bool,
}

pub struct Member<F: Folder> {
    journal: Journal<F>,
    /// Newer than in the journal if `who_is_news`.
    who: Who,
    who_is_news: bool,
    me: usize,
    nodes: usize,
    dice: u64,
    role: Role,
    leader: Option<usize>,
    leader_heard: Clock,
    /// Since when it is the leader, as far as this node knows.
    leader_since: Clock,
    /// The connection didn't break since the leader said the last time that it is the leader. So whatever
    /// comes on it is from the same program.
    leader_is_same: bool,
    /// What the leader's clock said, and when we heard it.
    leader_clock: Option<(Clock, Clock)>,
    /// Our list is like the leader's up to here.
    same: u64,
    /// What it sent and what isn't written yet.
    appends: Vec<Append>,
    /// The last round took so long.
    pause: Clock,
    /// When this node loses its patience.
    patience: Clock,
    ticked: Clock,
    /// When the last one of all messages and lines came.
    last_came: Clock,
    /// The last write to the disk, or the highest number if it was in this round.
    saved: Clock,
    /// If there is no other write until then, what is settled gets one of its own.
    next_save: Clock,
    links: Vec<bool>,
    /// The last id of each node, and whether it said that it takes part.
    seen: Vec<(u64, bool)>,
    /// Before this node is sure:
    welcomes: Vec<Option<Welcomed>>,
    hello_at: Clock,
    enough_since: Option<Clock>,
    lost: bool,
    /// It waits for a node that waits for this one.
    stuck_since: Option<Clock>,
    /// Lines that nobody took yet.
    held: VecDeque<Ask>,
    forwarded: BTreeMap<u64, Forwarded>,
    /// `get`s that can be answered here when the list is settled up to this entry.
    reads: Vec<(u64, Ask)>,
    /// The last time that there was a leader to take a line.
    had_leader: Clock,
    /// Whoever asked before this doesn't wait any more.
    not_before: Clock,
    next_number: u64,
    works_since: Clock,
    said_silence: bool,
    said_group: bool,
    out: Vec<Out>,
    pub limits: Limits,
}

fn next_random(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

impl<F: Folder> Member<F> {
    /// Node number `me` of this list. `seed` has to be another random number each time.
    pub fn open(folder: F, me: usize, list: &str, seed: u64, now: Clock) -> Result<Self> {
        let nodes = list.split(',').count();
        assert!(me < nodes && nodes < 0xf0);
        let mut dice = seed;
        let journal = Journal::open(folder, || {
            let id = next_random(&mut dice).max(1);
            let mut known = vec![0; nodes];
            known[me] = id;
            Who {
                me,
                list: list.into(),
                id,
                known,
                sure: false,
                floor: Pos::default(),
            }
        })?;
        let who = journal.who().clone();
        if who.list != list.as_bytes() || who.me != me {
            return Err(Error::Refused(format!(
                "this folder belongs to node {} of the list {}. A node always has to be started with the \
                 same number and the same list",
                who.me,
                String::from_utf8_lossy(&who.list)
            )));
        }
        let next_number = next_random(&mut dice);
        let mut member = Member {
            journal,
            who,
            who_is_news: false,
            me,
            nodes,
            dice,
            role: Role::Follower,
            leader: None,
            leader_heard: 0,
            leader_since: 0,
            leader_is_same: false,
            leader_clock: None,
            same: 0,
            appends: Vec::new(),
            pause: 0,
            patience: 0,
            ticked: now,
            last_came: 0,
            saved: now,
            next_save: now + SAVE,
            links: vec![false; nodes],
            seen: vec![(0, true); nodes],
            welcomes: (0..nodes).map(|_| None).collect(),
            hello_at: now,
            enough_since: None,
            lost: false,
            stuck_since: None,
            held: VecDeque::new(),
            forwarded: BTreeMap::new(),
            reads: Vec::new(),
            had_leader: 0,
            not_before: 0,
            next_number,
            works_since: now,
            said_silence: false,
            said_group: false,
            out: Vec::new(),
            limits: LIMITS,
        };
        member.be_patient(now);
        Ok(member)
    }

    pub fn journal(&self) -> &Journal<F> {
        &self.journal
    }

    pub fn is_leader(&self) -> bool {
        matches!(self.role, Role::Leader(_))
    }

    /// Does it take part?
    pub fn is_sure(&self) -> bool {
        self.who.sure
    }

    /// After it lost its folder: does it have again what it may have had?
    pub fn has_all(&self) -> bool {
        self.who.sure && self.journal.last() >= self.who.floor
    }

    /// What has to be done now, in this order. Whatever it promises is safe on the disk.
    pub fn take_out(&mut self) -> Vec<Out> {
        std::mem::take(&mut self.out)
    }

    /// Is this many nodes more than half?
    fn enough(&self, nodes: usize) -> bool {
        nodes > self.nodes / 2
    }

    fn others(&self) -> impl Iterator<Item = usize> {
        let me = self.me;
        (0..self.nodes).filter(move |node| *node != me)
    }

    fn name(&self, node: usize) -> String {
        let list = String::from_utf8_lossy(&self.who.list);
        format!("node {node} ({})", list.split(',').nth(node).unwrap_or("?"))
    }

    fn send(&mut self, to: usize, body: Body) {
        let message = Message {
            from: self.me,
            known: self.who.known.clone(),
            id: self.who.id,
            sure: self.who.sure,
            group: self.journal.group(),
            body,
        };
        self.out.push(Out::Send(to, message));
    }

    fn send_all(&mut self, body: Body) {
        for node in self.others() {
            self.send(node, body.clone());
        }
    }

    fn be_patient(&mut self, now: Clock) {
        self.patience = now + PATIENCE + next_random(&mut self.dice) % PATIENCE;
    }

    fn term(&self) -> u64 {
        self.journal.promise().term
    }

    /// Nobody gets our vote whose list ends before this.
    fn vote_floor(&self) -> Pos {
        self.journal.last().max(self.who.floor)
    }

    fn write(&mut self, promise: Option<Promise>, entries: Option<(u64, &[Entry])>) -> Result<()> {
        self.journal.write(Update {
            who: self.who_is_news.then(|| self.who.clone()),
            promise,
            entries,
        })?;
        self.who_is_news = false;
        // Unless it took longer, which only the next tick knows.
        self.saved = Clock::MAX;
        Ok(())
    }

    /// Something came from this node, even if it isn't a whole message yet.
    pub fn heard(&mut self, now: Clock, node: usize) {
        if self.leader == Some(node) && self.leader_is_same && self.leader_heard < now {
            self.leader_heard = now;
            self.be_patient(now);
        }
        match &mut self.role {
            Role::Leader(lead) => lead.others[node].heard = lead.others[node].heard.max(now),
            // It is there, but its disk is slow, and it can't promise its vote before that is written down.
            Role::Candidate { yes, since, .. } if yes[node].is_none() && now < *since + VOTE => {
                self.patience = self.patience.max(now + PATIENCE);
            }
            _ => {}
        }
    }

    /// The way to another node works now, or it doesn't any more. What was on it may be lost.
    pub fn link(&mut self, node: usize, works: bool) {
        self.links[node] = works;
        if let Role::Leader(lead) = &mut self.role {
            lead.others[node].sent = None;
        }
        if !works {
            self.lost_from(node);
        }
    }

    /// What another node said last may be lost.
    pub fn lost_from(&mut self, node: usize) {
        for forwarded in self.forwarded.values_mut() {
            forwarded.gone |= forwarded.to == node;
        }
        if self.leader == Some(node) {
            self.leader_is_same = false;
        }
    }

    /// A client of this node wants this, since `since`: only writes, or only `get`s.
    pub fn ask(&mut self, number: u64, ops: Vec<Op>, since: Clock) {
        self.last_came = self.last_came.max(since);
        let ask = Ask {
            asker: Asker::Here(number),
            ops,
            since,
            until: since + LONGEST,
        };
        match since < self.not_before {
            true => self.answer(ask.asker, Reply::Refused),
            false => self.held.push_back(ask),
        }
    }

    /// This program was held up for so long that nobody waits any more for what was asked before `time`.
    /// What isn't in the list yet must not get there now.
    pub fn too_late_for(&mut self, time: Clock) {
        self.not_before = time;
        let mut asks = std::mem::take(&mut self.held);
        if let Role::Leader(lead) = &mut self.role {
            asks.append(&mut lead.small);
            lead.big.iter_mut().for_each(|big| asks.append(big));
        }
        for ask in asks {
            self.answer(ask.asker, Reply::Refused);
        }
    }

    fn answer(&mut self, asker: Asker, reply: Reply) {
        match asker {
            Asker::Here(number) => self.out.push(Out::Answer(number, reply)),
            Asker::Node { node, number } => self.send(node, Body::Done { number, reply }),
        }
    }

    /// This was not done. It can still be done by somebody else.
    fn give_back(&mut self, ask: Ask) {
        match ask.asker {
            Asker::Here(_) => self.held.push_front(ask),
            asker => self.answer(asker, Reply::Refused),
        }
    }

    /// What another node said. It was here at `came` already, but there was no time for it until now.
    pub fn message(&mut self, now: Clock, came: Clock, message: Message) -> Result<()> {
        // Something that came later was here before it: then nobody knows how long it was held up.
        let came = if came >= self.last_came { came } else { now };
        self.last_came = self.last_came.max(came);
        let Message {
            from,
            known,
            id,
            sure,
            group,
            body,
        } = message;
        if from >= self.nodes || from == self.me || known.len() != self.nodes || id == 0 {
            return Ok(());
        }
        let my_group = self.journal.group();
        if group != 0 && my_group != 0 && group != my_group {
            if !self.said_group {
                self.said_group = true;
                self.out.push(Out::Say(format!(
                    "{} belongs to another group, which didn't get its writes from this one. Did more \
                     than one node start with an empty folder?",
                    self.name(from)
                )));
            }
            return Ok(());
        }
        let (old_id, was_sure) = std::mem::replace(&mut self.seen[from], (id, sure));
        if old_id != id && self.leader == Some(from) {
            self.leader_is_same = false;
        }
        if let Role::Leader(lead) = &mut self.role {
            let other = &mut lead.others[from];
            if old_id != id && old_id != 0 {
                // It has lost its folder, and with it all that we know of its list. Or this is a late
                // message from the time before.
                other.same = 0;
            }
            if sure && (!was_sure || old_id != id) {
                other.sent = None;
                other.doubts = true;
            }
        }
        for (node, heard) in known.iter().enumerate() {
            let heard = if node == from { id } else { *heard };
            if self.who.known[node] == 0 && heard != 0 {
                self.who.known[node] = heard;
                self.who_is_news = true;
            }
        }
        match body {
            Body::Hello => {
                // The other one relies on it that we remember.
                if self.who_is_news {
                    self.write(None, None)?;
                }
                let (term, last) = (self.term(), self.vote_floor());
                self.send(from, Body::Welcome { term, last });
                return Ok(());
            }
            Body::Welcome { term, last } => {
                self.welcomes[from] = Some(Welcomed {
                    my_id: known[self.me],
                    sure,
                    group,
                    term,
                    last,
                });
                return Ok(());
            }
            _ if !self.who.sure || !sure => return Ok(()),
            _ => {}
        }
        match body {
            Body::Hello | Body::Welcome { .. } => {}
            Body::Lead { term } => {
                if term == self.term() && self.leader == Some(from) {
                    self.stop_following();
                    self.stand(now, false)?;
                }
            }
            Body::AskVote { trial, term, last } => self.vote(now, from, trial, term, last)?,
            Body::Vote { trial, term, yes } => {
                if term > self.term() && !yes {
                    return self.follow(term, None);
                }
                let asked = self.term() + trial as u64;
                match &mut self.role {
                    Role::Candidate {
                        trial: mine,
                        yes: got,
                        ..
                    } if *mine == trial && (term == asked || !yes) => {
                        got[from] = Some(yes);
                    }
                    _ => {}
                }
                self.count_votes(now)?;
            }
            Body::Append {
                term,
                beat,
                before,
                settled,
                entries,
            } => {
                if self.obey(now, from, term)? {
                    let entries = self.find_mine(from, entries);
                    self.appends.push(Append {
                        from,
                        term,
                        beat,
                        before,
                        settled,
                        entries,
                    });
                } else {
                    self.appended(from, beat, false, false, 0);
                }
            }
            Body::Beat {
                term,
                beat,
                settled,
                clock,
            } => {
                if self.obey(now, from, term)? {
                    self.leader_clock = Some((clock, now));
                    let settled = settled.min(self.same);
                    self.journal.settle(settled);
                }
                let (term, index) = (self.term(), self.same);
                self.send(from, Body::Beaten { term, beat, index });
            }
            Body::Appended { term, .. } | Body::Beaten { term, .. } if term > self.term() => {
                self.follow(term, None)?;
            }
            Body::Appended {
                term,
                beat,
                yes,
                whole,
                index,
            } => {
                let last = self.journal.last().index;
                let answered = match &self.role {
                    Role::Leader(lead) => lead.beat,
                    _ => 0,
                };
                if let Some(other) = self.other(now, from, term, beat) {
                    if yes && index <= last {
                        other.same = other.same.max(index);
                        other.next = other.next.max(index + 1);
                    } else {
                        // It may have less than it had, if it lost its folder.
                        other.next = index.min(last) + 1;
                        other.same = other.same.min(index);
                    }
                    other.sent = None;
                    other.answered = answered;
                    other.whole |= whole;
                }
            }
            Body::Beaten { term, beat, index } => {
                if let Some(other) = self.other(now, from, term, beat) {
                    // An older beat says nothing about what came after it.
                    let is_new = other.sent.is_none() && beat > other.answered;
                    other.doubts |= is_new && index + 1 < other.next;
                }
            }
            Body::Forward {
                term,
                number,
                until,
                ops,
            } => {
                let node = from;
                let ask = Ask {
                    asker: Asker::Node { node, number },
                    ops,
                    since: now,
                    until,
                };
                let gets = ask.ops.iter().filter(|op| op.is_get()).count();
                let good = !ask.ops.is_empty() && (gets == 0 || gets == ask.ops.len());
                if good && self.is_leader() && term == self.term() && came <= until {
                    self.take(ask, now > until);
                } else {
                    self.answer(ask.asker, Reply::Refused);
                }
            }
            Body::Done { number, reply } => {
                if let Some(Forwarded { mut ask, .. }) = self.forwarded.remove(&number) {
                    match reply {
                        Reply::Refused => self.held.push_front(ask),
                        Reply::SettledAt(index) => {
                            // As far as our list is like the leader's, that holds for ours too.
                            self.journal.settle(index.min(self.same));
                            // With a disk that needs very long, another node is the better one to ask.
                            let is_slow = self.pause >= SLOW;
                            ask.until = now + if is_slow { 0 } else { STANDSTILL };
                            self.reads.push((index, ask));
                        }
                        reply => self.answer(ask.asker, reply),
                    }
                }
            }
        }
        Ok(())
    }

    /// Another node said this to us as the leader of this term.
    fn other(&mut self, now: Clock, from: usize, term: u64, beat: u64) -> Option<&mut Other> {
        let now_term = self.term();
        match &mut self.role {
            Role::Leader(lead) if term == now_term && beat <= lead.beat => {
                let other = &mut lead.others[from];
                other.heard = now;
                other.beat = other.beat.max(beat);
                Some(other)
            }
            _ => None,
        }
    }

    fn vote(&mut self, now: Clock, from: usize, trial: bool, term: u64, last: Pos) -> Result<()> {
        let Promise {
            term: my_term,
            vote,
        } = self.journal.promise();
        let new_enough = last >= self.vote_floor();
        if term > my_term && self.leader == Some(from) {
            // Whoever asks for votes is no leader any more.
            self.stop_following();
        }
        let yes;
        if trial {
            let loyal = match self.leader {
                Some(_) => self.is_leader() || now < self.leader_heard + LOYAL,
                None => false,
            };
            yes = term > my_term && new_enough && !loyal;
        } else {
            let free = term > my_term || matches!(vote, Vote::Free) || vote == Vote::For(from);
            yes = term >= my_term && free && new_enough;
            let promise = Promise {
                term: term.max(my_term),
                vote: match yes {
                    true => Vote::For(from),
                    false if term > my_term => Vote::Free,
                    false => vote,
                },
            };
            if term > my_term {
                self.stop_following();
            }
            if promise != self.journal.promise() {
                self.write(Some(promise), None)?;
            }
            if yes {
                self.be_patient(now);
            }
        }
        let term = if yes { term } else { self.term() };
        self.send(from, Body::Vote { trial, term, yes });
        Ok(())
    }

    /// Gives up whatever role this node had, and with it what it had begun.
    fn stop_following(&mut self) {
        self.leader = None;
        self.leader_clock = None;
        self.same = 0;
        for forwarded in self.forwarded.values_mut() {
            forwarded.gone = true;
        }
        if let Role::Leader(lead) = std::mem::replace(&mut self.role, Role::Follower) {
            let big = lead.big.into_iter().flatten();
            for ask in lead.small.into_iter().chain(big) {
                self.give_back(ask);
            }
            for read in lead.reads {
                self.give_back(read.ask);
            }
            for write in lead.writes {
                self.answer(write.asker, Reply::Unknown);
            }
        }
    }

    fn follow(&mut self, term: u64, leader: Option<usize>) -> Result<()> {
        self.stop_following();
        if term > self.term() {
            let vote = Vote::Free;
            self.write(Some(Promise { term, vote }), None)?;
        }
        self.leader = leader;
        Ok(())
    }

    /// Is this the leader of a term that isn't over? Then it is ours.
    fn obey(&mut self, now: Clock, from: usize, term: u64) -> Result<bool> {
        if term < self.term() {
            return Ok(false);
        }
        if term == self.term() && self.is_leader() {
            return Err(Error::Refused(format!(
                "{} is the leader at the same time as this node, which can't be. Was an old copy of a \
                 folder put back?",
                self.name(from)
            )));
        }
        if term > self.term() || self.leader != Some(from) {
            self.follow(term, Some(from))?;
            self.leader_since = now;
        }
        self.leader_heard = now;
        self.leader_is_same = true;
        self.be_patient(now);
        Ok(true)
    }

    /// Puts in the big values that this node passed on to the leader itself, so that they don't come back
    /// over the network. `None` if one of them isn't here any more.
    fn find_mine(&self, leader: usize, entries: Vec<Sent>) -> Option<Vec<Entry>> {
        let entries = entries.into_iter().map(|sent| match sent {
            Sent::New(entry) => Some(entry),
            Sent::Yours {
                term,
                number,
                op,
                until,
            } => {
                let forwarded = self.forwarded.get(&number).filter(|f| f.to == leader)?;
                let what = What::of(forwarded.ask.ops.get(op as usize)?.clone(), until)?;
                Some(Entry { term, what })
            }
        });
        entries.collect()
    }

    fn appended(&mut self, to: usize, beat: u64, yes: bool, whole: bool, index: u64) {
        let term = self.term();
        self.send(
            to,
            Body::Appended {
                term,
                beat,
                yes,
                whole,
                index,
            },
        );
    }

    /// Writes what the leader has sent, unless there is a later term meanwhile.
    fn append_all(&mut self) -> Result<()> {
        for append in std::mem::take(&mut self.appends) {
            let Append { from, beat, .. } = append;
            let is_ours = append.term == self.term() && self.leader == Some(from);
            match append.entries {
                _ if !is_ours => self.appended(from, beat, false, false, 0),
                None => self.appended(from, beat, false, true, append.before.index),
                Some(entries) => {
                    let (yes, index) = self.append(append.before, append.settled, &entries)?;
                    self.appended(from, beat, yes, false, index);
                }
            }
        }
        Ok(())
    }

    /// Makes our list like the leader's. Says up to where it is, or where to try again.
    fn append(&mut self, before: Pos, settled: u64, entries: &[Entry]) -> Result<(bool, u64)> {
        match self.journal.term_at(before.index) {
            None => return Ok((false, self.journal.last().index)),
            Some(term) if term != before.term => {
                let first = self.journal.first_of(term);
                return Ok((false, first.saturating_sub(1).max(self.journal.settled())));
            }
            Some(_) => {}
        }
        let known = entries.iter().zip(before.index + 1..);
        let known = known
            .take_while(|(entry, index)| self.journal.term_at(*index) == Some(entry.term))
            .count();
        let new = &entries[known..];
        if !new.is_empty() {
            let first = before.index + 1 + known as u64;
            if first <= self.journal.settled() {
                return Err(Error::Refused(
                    "the leader has other writes than this node, which can't be. Was an old copy of a \
                     folder put back?"
                        .into(),
                ));
            }
            self.write(None, Some((first, new)))?;
        }
        self.same = self.same.max(before.index + entries.len() as u64);
        self.journal.settle(settled.min(self.same));
        Ok((true, before.index + entries.len() as u64))
    }

    /// The time goes on, or nothing else happens.
    pub fn tick(&mut self, now: Clock) -> Result<()> {
        let pause = now - self.ticked;
        self.ticked = now;
        self.pause = pause;
        if pause > PATIENCE / 2 {
            // This program was held up itself. What the others said meanwhile may still be on its way.
            self.leader_heard = (self.leader_heard + pause).min(now);
            self.patience = self.patience.max(now + PATIENCE / 2);
            if let Role::Leader(lead) = &mut self.role {
                for other in &mut lead.others {
                    other.heard = (other.heard + pause).min(now);
                }
            }
        }

        // Whatever can be answered is answered before anything is too late.
        self.settle(now);
        self.read()?;
        if pause >= SLOW {
            self.hand_over(now);
        }

        if !self.who.sure {
            self.make_sure(now)?;
        } else if let Role::Leader(lead) = &mut self.role {
            lead.beat_now |= now >= lead.beat_at + BEAT;
            let there = lead.others.iter().filter(|o| now < o.heard + ALONE);
            let there = 1 + there.count();
            let settled = self.journal.settled();
            let waits = |read: &Read| read.index.is_some_and(|index| index > settled);
            if lead.writes.is_empty() && !lead.reads.iter().any(waits) {
                lead.got_on = now;
            }
            for other in &mut lead.others {
                if other.sent.is_some_and(|sent| now >= sent + LOST) {
                    other.sent = None;
                    other.doubts = true;
                }
            }
            let stands = now >= lead.got_on + STANDSTILL;
            let is_late = |since: Clock| stands && now >= since + WRITE || now >= since + LONGEST;
            let late = |write: &Unsettled| is_late(write.since);
            let mut over = Vec::new();
            while lead.writes.front().is_some_and(late) {
                let write = lead.writes.pop_front().unwrap();
                lead.unsettled_bytes -= write.bytes;
                over.push(write.asker);
            }
            let (late, reads): (Vec<_>, _) =
                std::mem::take(&mut lead.reads)
                    .into_iter()
                    .partition(|read: &Read| {
                        // As long as it waits for writes, it has as much time as they have.
                        match waits(read) {
                            true => is_late(read.ask.since),
                            false => now >= read.ask.since + WRITE,
                        }
                    });
            lead.reads = reads;
            over.extend(late.iter().map(|read| read.ask.asker));
            for asker in over {
                self.answer(asker, Reply::Unknown);
            }
            if !self.enough(there) {
                self.stop_following();
                self.be_patient(now);
            }
        } else if now >= self.patience {
            self.stop_following();
            self.be_patient(now);
            self.stand(now, true)?;
        }

        for (number, mut forwarded) in std::mem::take(&mut self.forwarded) {
            let is_get = forwarded.ask.ops[0].is_get();
            // More than half of the nodes have promised a later term to the new leader. So whatever the old
            // one still takes can't be settled behind something that is asked now.
            let is_past = forwarded.term < self.term()
                && self.leader.is_some()
                && now >= self.leader_since + SETTLED_IN;
            let late = if is_past {
                0
            } else if forwarded.gone {
                FORWARD_IS_OVER
            } else {
                LONGEST
            };
            if forwarded.gone && is_get {
                self.held.push_front(forwarded.ask);
            } else if now >= forwarded.sent + late {
                self.answer(forwarded.ask.asker, Reply::Unknown);
            } else {
                forwarded.gone |= Some(forwarded.to) != self.leader;
                self.forwarded.insert(number, forwarded);
            }
        }
        // If the votes that are missing come late, because of a slow disk, a line doesn't have to start again.
        let hopes = match &self.role {
            Role::Candidate { trial, since, .. } => !trial && now < since + VOTE,
            _ => false,
        };
        let has_leader = self.is_leader() || self.leader_to_ask(now).is_some();
        if has_leader || hopes {
            self.had_leader = now;
        }

        if self.saved > now {
            // Such a small thing must not keep a slow disk from its real work.
            self.saved = now;
            self.next_save = now + (5 * pause).clamp(SAVE, 15 * SAVE);
        }
        let news = self.journal.settled_is_news() || self.who_is_news;
        if !news {
            self.next_save = now + SAVE;
        } else if now >= self.next_save && (has_leader || self.who_is_news) {
            // Without a leader, the disk may be needed for a vote soon.
            self.write(None, None)?;
        }
        self.watch(now);
        Ok(())
    }

    /// This leader was held up for long, most likely by its disk. If more than half of the nodes have
    /// everything already without it, they are quicker, and one of them should lead. If they need this node
    /// or are as slow themselves, nothing would be better with another leader.
    fn hand_over(&mut self, now: Clock) {
        let last = self.journal.last().index;
        let Role::Leader(lead) = &self.role else {
            return;
        };
        let ready = |node: &usize| {
            lead.others[*node].same == last && self.links[*node] && self.seen[*node].1
        };
        let ready: Vec<usize> = self.others().filter(ready).collect();
        if lead.unsaved.is_empty() && self.enough(ready.len()) && self.journal.settled() == last {
            let to = ready[0];
            let term = self.term();
            self.stop_following();
            self.patience = now + AWAY;
            self.send(to, Body::Lead { term });
        }
    }

    /// Tells the person when nothing works for a while, and when it works again.
    fn watch(&mut self, now: Clock) {
        let works = match &self.role {
            Role::Leader(lead) => self.journal.settled() >= lead.start,
            _ => self.leader.is_some(),
        };
        if works {
            self.works_since = now;
            if std::mem::take(&mut self.said_silence) {
                self.out.push(Out::Say(
                    "more than half of the nodes work together again".into(),
                ));
            }
        } else if now >= self.works_since + SILENCE && !self.said_silence && !self.lost {
            self.said_silence = true;
            let what =
                "this node doesn't reach more than half of the nodes, or they have just started: \
                        until then every answer is retry";
            self.out.push(Out::Say(what.into()));
        }
    }

    /// See [`the start of this file`](self).
    fn make_sure(&mut self, now: Clock) -> Result<()> {
        let mine = self.who.id;
        let welcomes = || self.welcomes.iter().flatten();
        let lost = welcomes().any(|w| w.my_id != mine);
        let all = welcomes().count() + 1 == self.nodes;
        if lost {
            if !self.lost {
                self.lost = true;
                self.out.push(Out::Say(
                    "this node was in the group before, and its folder is empty now. It takes part again \
                     as soon as all the other nodes are there"
                        .into(),
                ));
            }
            let mut groups = welcomes().map(|w| w.group).filter(|group| *group != 0);
            let group = groups.next();
            if all && welcomes().all(|w| w.sure) && groups.all(|other| Some(other) == group) {
                let term = welcomes().map(|w| w.term).max().unwrap_or(0);
                self.who.floor = welcomes().map(|w| w.last).max().unwrap_or_default();
                self.who.sure = true;
                self.who_is_news = true;
                self.lost = false;
                let vote = Vote::Forgotten;
                self.write(Some(Promise { term, vote }), None)?;
            } else if all && now >= *self.stuck_since.get_or_insert(now) + SILENCE {
                self.stuck_since = Some(Clock::MAX - SILENCE);
                self.out.push(Out::Say(
                    "another node has an empty folder too, or is of another group. What they have \
                     forgotten can be something that was answered with ok, so these nodes can't go on \
                     by themselves. A folder that is still good can be read with scan while its node is \
                     stopped"
                        .into(),
                ));
            }
        } else {
            let enough = self.enough(welcomes().count() + 1);
            let since = *self.enough_since.get_or_insert(now);
            if !enough {
                self.enough_since = None;
            } else if all || now >= since + ALL {
                self.who.sure = true;
                self.who_is_news = true;
                self.write(None, None)?;
            }
        }
        if self.who.sure {
            self.be_patient(now);
        } else if now >= self.hello_at {
            self.hello_at = now + HELLO;
            for node in self.others() {
                if self.welcomes[node].as_ref().is_none_or(|w| !w.sure) {
                    self.send(node, Body::Hello);
                }
            }
        }
        Ok(())
    }

    /// Asks for votes.
    fn stand(&mut self, now: Clock, trial: bool) -> Result<()> {
        // Its own vote is a vote like any other.
        if self.journal.last() < self.who.floor {
            return Ok(());
        }
        let mut yes = vec![None; self.nodes];
        yes[self.me] = Some(true);
        self.role = Role::Candidate {
            trial,
            yes,
            since: now,
        };
        let term = self.term() + 1;
        if !trial {
            let vote = Vote::For(self.me);
            self.write(Some(Promise { term, vote }), None)?;
        }
        let last = self.journal.last();
        self.send_all(Body::AskVote { trial, term, last });
        self.count_votes(now)
    }

    /// Only for the tests: asks for votes at once and without a trial. That is no way to treat a leader,
    /// but nothing may go wrong with it.
    pub fn stand_now(&mut self, now: Clock) -> Result<()> {
        if self.who.sure {
            self.stop_following();
            self.stand(now, false)?;
        }
        Ok(())
    }

    fn count_votes(&mut self, now: Clock) -> Result<()> {
        let Role::Candidate { trial, yes, .. } = &self.role else {
            return Ok(());
        };
        if !self.enough(yes.iter().filter(|yes| **yes == Some(true)).count()) {
            return Ok(());
        }
        if *trial {
            return self.stand(now, false);
        }
        let entry = Entry {
            term: self.term(),
            what: What::Start(self.who.id),
        };
        // It goes to the others and to the disk in this round, together with what waits here.
        let start = self.journal.last().index + 1;
        self.leader = Some(self.me);
        self.leader_since = now;
        self.role = Role::Leader(Box::new(Lead {
            start,
            beat: 0,
            beat_at: now,
            beat_now: true,
            others: vec![
                Other {
                    next: start,
                    heard: now,
                    ..Other::default()
                };
                self.nodes
            ],
            small: VecDeque::new(),
            big: (0..self.nodes).map(|_| VecDeque::new()).collect(),
            turn: 0,
            unsaved: vec![entry],
            newest: None,
            writes: VecDeque::new(),
            unsettled_bytes: 0,
            got_on: now,
            reads: Vec::new(),
            look_from: Vec::new(),
            look_at: now,
            look_behind: start,
        }));
        if self.journal.unsettled_has_end() {
            if let Role::Leader(lead) = &mut self.role {
                lead.know_newest(&self.journal);
            }
        }
        Ok(())
    }

    /// As the leader: this will be done here. If it is `old`, it came in time, but this node was busy, and
    /// it may have got `retry` meanwhile. Then nothing that comes from now on may get in front of it, so it
    /// doesn't wait for a turn.
    fn take(&mut self, mut ask: Ask, old: bool) {
        if old {
            ask.until = Clock::MAX;
        }
        let Role::Leader(lead) = &mut self.role else {
            return self.give_back(ask);
        };
        if ask.ops[0].is_get() {
            lead.beat_now = true;
            let beat = lead.beat + 1;
            let index = None;
            lead.reads.push(Read { ask, beat, index });
        } else if old || ask.bytes() <= self.limits.big {
            lead.small.push_back(ask);
        } else {
            let from = match ask.asker {
                Asker::Here(_) => self.me,
                Asker::Node { node, .. } => node,
            };
            lead.big[from].push_back(ask);
        }
    }

    /// The leader, its clock then, and when it was read, if lines can be passed on to it. Not if it has been
    /// silent for a while: there may soon be another one, and what is on its way to this one has to wait.
    fn leader_to_ask(&self, now: Clock) -> Option<(usize, Clock, Clock)> {
        let leader = self.leader.filter(|leader| self.links[*leader])?;
        if now >= self.leader_heard + LOYAL {
            return None;
        }
        let (clock, heard) = self.leader_clock?;
        Some((leader, clock, heard))
    }

    /// Does what has gathered since the last time, up to the point where the disk is needed. What it hands
    /// over should be on its way before [`save`](Member::save).
    pub fn round(&mut self, now: Clock) -> Result<()> {
        self.pass_on(now);
        self.settle(now);
        self.read()?;
        self.take_turns(now)?;
        self.beat(now);
        Ok(())
    }

    /// The second half of a round: what has to be on the disk.
    pub fn save(&mut self, now: Clock) -> Result<()> {
        if let Role::Leader(lead) = &mut self.role {
            let entries = std::mem::take(&mut lead.unsaved);
            if !entries.is_empty() {
                let first = self.journal.last().index + 1;
                self.write(None, Some((first, &entries)))?;
            }
        }
        self.append_all()?;
        self.settle(now);
        // A group of one node has nobody to wait for.
        self.read()?;
        self.send_entries(now)
    }

    /// The lines that wait here go to the leader.
    fn pass_on(&mut self, now: Clock) {
        let forwarded = self.forwarded.values().map(|f| f.ask.bytes());
        let mut big: usize = forwarded.filter(|bytes| *bytes > self.limits.big).sum();
        // What came in while the disk needed very long has waited enough. Another node is quicker.
        let is_slow = self.pause >= SLOW && !self.is_leader();
        for ask in std::mem::take(&mut self.held) {
            if is_slow || now >= ask.until || now >= ask.since.max(self.had_leader) + HOLD {
                self.answer(ask.asker, Reply::Refused);
                continue;
            }
            if self.is_leader() {
                self.take(ask, false);
                continue;
            }
            let bytes = ask.bytes();
            let leader = self.leader_to_ask(now);
            let Some((to, clock, heard)) =
                leader.filter(|_| bytes <= self.limits.big || big < self.limits.forward)
            else {
                self.held.push_back(ask);
                continue;
            };
            if bytes > self.limits.big {
                big += bytes;
            }
            let number = self.next_number;
            self.next_number = number.wrapping_add(1);
            let (term, ops) = (self.term(), ask.ops.clone());
            let until = clock + (now - heard) + FORWARD;
            self.send(
                to,
                Body::Forward {
                    term,
                    number,
                    until,
                    ops,
                },
            );
            let (sent, gone) = (now, false);
            let forwarded = Forwarded {
                ask,
                sent,
                term,
                to,
                gone,
            };
            self.forwarded.insert(number, forwarded);
        }
    }

    /// As the leader: puts lines into the list, and sends them to the others at once.
    fn take_turns(&mut self, now: Clock) -> Result<()> {
        let term = self.term();
        let before = self.journal.last();
        let Role::Leader(lead) = &mut self.role else {
            return Ok(());
        };
        let mut asks = Vec::new();
        let mut bytes = 0;
        let mut late = Vec::new();
        while bytes < self.limits.unsettled {
            let mut next = lead.small.pop_front();
            if next.is_none() && lead.unsettled_bytes + bytes < self.limits.unsettled {
                for _ in 0..self.nodes {
                    lead.turn = (lead.turn + 1) % self.nodes;
                    next = next.or_else(|| lead.big[lead.turn].pop_front());
                    if next.is_some() {
                        break;
                    }
                }
            }
            match next {
                None => break,
                // Whoever passed it on may have said `retry` already.
                Some(ask) if now > ask.until => late.push(ask.asker),
                Some(ask) => {
                    bytes += ask.bytes();
                    asks.push(ask);
                }
            }
        }
        let wall = self.journal.now();
        for ask in asks {
            // First of all, so that the entries of the lines follow each other.
            for op in &ask.ops {
                if let Op::Swap(key, ..) = op {
                    lead.end_if_over(&self.journal, term, key, wall);
                }
            }
            let first = lead.end(&self.journal) + 1;
            let bytes = ask.bytes();
            let mut no = Vec::new();
            for (line, op) in (0..).zip(ask.ops) {
                if let Op::Swap(key, old, _) = &op {
                    if !lead.is_value(&self.journal, key, old)? {
                        no.push(line);
                        continue;
                    }
                }
                let until = match &op {
                    Op::Put(_, _, Some(seconds)) => {
                        lead.know_newest(&self.journal);
                        Some(wall.saturating_add(seconds.saturating_mul(1000)))
                    }
                    _ => None,
                };
                // There are no gets among them.
                if let Some(what) = What::of(op, until) {
                    lead.add(lead.end(&self.journal) + 1, Entry { term, what });
                }
            }
            // Only what is asked from now on says that this was still the leader then.
            lead.beat_now |= !no.is_empty();
            let beat = if no.is_empty() { 0 } else { lead.beat + 1 };
            lead.unsettled_bytes += bytes;
            lead.writes.push_back(Unsettled {
                asker: ask.asker,
                since: ask.since,
                first,
                last: lead.end(&self.journal),
                bytes,
                no,
                beat,
            });
        }
        let mut reads = std::mem::take(&mut lead.reads);
        for read in reads.iter_mut().filter(|read| read.index.is_none()) {
            for op in &read.ask.ops {
                if let Op::Get(key) = op {
                    lead.end_if_over(&self.journal, term, key, wall);
                }
            }
            read.index = Some(lead.end(&self.journal));
        }
        lead.reads = reads;
        lead.look_for_ends(&self.journal, term, now, wall);
        // As much of it as is sent at once.
        let mut entries = Vec::new();
        let mut bytes = 0;
        for entry in &lead.unsaved {
            if bytes >= self.limits.append {
                break;
            }
            bytes += entry.bytes();
            entries.push(entry.clone());
        }
        for asker in late {
            self.answer(asker, Reply::Refused);
        }
        if entries.is_empty() {
            return Ok(());
        }
        for node in self.others() {
            let Role::Leader(lead) = &mut self.role else {
                return Ok(());
            };
            let other = &mut lead.others[node];
            let ready = other.sent.is_none() && other.next == before.index + 1 && !other.doubts;
            if ready && self.links[node] && self.seen[node].1 {
                other.sent = Some(now);
                self.send_append(node, before, entries.clone());
            }
        }
        Ok(())
    }

    fn send_append(&mut self, node: usize, before: Pos, entries: Vec<Entry>) {
        let Role::Leader(lead) = &self.role else {
            return;
        };
        // What this node passed on itself, it has already.
        let whole = lead.others[node].whole;
        let mut entries: Vec<Sent> = entries.into_iter().map(Sent::New).collect();
        for write in lead.writes.iter().filter(|_| !whole) {
            let Asker::Node { node: by, number } = write.asker else {
                continue;
            };
            for index in write.first..=write.last {
                let place = index.checked_sub(before.index + 1);
                let entry = place.and_then(|place| entries.get_mut(place as usize));
                if let (true, Some(Sent::New(entry))) = (by == node, entry) {
                    if entry.bytes() > self.limits.big {
                        let until = match entry.what {
                            What::Put(_, _, until) => until,
                            _ => None,
                        };
                        let (term, op) = (entry.term, write.line_of(index));
                        entries[place.unwrap() as usize] = Sent::Yours {
                            term,
                            number,
                            op,
                            until,
                        };
                    }
                }
            }
        }
        let body = Body::Append {
            term: self.term(),
            beat: lead.beat,
            before,
            settled: self.journal.settled(),
            entries,
        };
        self.send(node, body);
    }

    fn beat(&mut self, now: Clock) {
        let Role::Leader(lead) = &mut self.role else {
            return;
        };
        if !std::mem::take(&mut lead.beat_now) {
            return;
        }
        lead.beat += 1;
        lead.beat_at = now;
        let (beat, others) = (lead.beat, lead.others.clone());
        let (term, clock) = (self.term(), now);
        for node in self.others() {
            let settled = self.journal.settled().min(others[node].same);
            self.send(
                node,
                Body::Beat {
                    term,
                    beat,
                    settled,
                    clock,
                },
            );
        }
    }

    /// As the leader: what more than half of the nodes have on their disks is settled. And a `no` is sure when
    /// they have answered to its beat as well.
    fn settle(&mut self, now: Clock) {
        let Role::Leader(lead) = &mut self.role else {
            return;
        };
        let last = self.journal.last().index;
        let index = more_than_half(lead, self.me, last, |other| other.same);
        if index >= lead.start.max(self.journal.settled() + 1) {
            self.journal.settle(index);
            lead.got_on = now;
        }
        let settled = self.journal.settled();
        let end = lead.end(&self.journal);
        lead.forget_settled(settled, end, self.limits.keys);
        let beat = more_than_half(lead, self.me, lead.beat, |other| other.beat);
        let is_sure = |write: &Unsettled| write.last <= settled && write.beat <= beat;
        let mut done = Vec::new();
        while lead.writes.front().is_some_and(is_sure) {
            let write = lead.writes.pop_front().unwrap();
            lead.unsettled_bytes -= write.bytes;
            lead.got_on = now;
            done.push(write);
        }
        for write in done {
            let numbers = write.first..=write.last;
            let oks = numbers.map(|index| Answer::Ok(self.journal.writes_up_to(index)));
            let mut answers: Vec<Answer> = oks.collect();
            if !write.no.is_empty() {
                let mut oks = answers.into_iter();
                let mut no = write.no.iter().peekable();
                let lines = 0..(oks.len() + no.len()) as u32;
                let answer = |line| {
                    no.next_if_eq(&&line)
                        .map_or_else(|| oks.next(), |_| Some(Answer::No))
                };
                answers = lines.filter_map(answer).collect();
            }
            self.answer(write.asker, Reply::Answers(answers));
        }
    }

    fn send_entries(&mut self, now: Clock) -> Result<()> {
        for node in self.others() {
            let Role::Leader(lead) = &mut self.role else {
                return Ok(());
            };
            let other = &mut lead.others[node];
            let news = other.doubts || other.next <= self.journal.last().index;
            if other.sent.is_some() || !self.links[node] || !self.seen[node].1 || !news {
                continue;
            }
            other.doubts = false;
            other.sent = Some(now);
            let index = other.next - 1;
            let entries = self.journal.entries(index + 1, self.limits.append)?;
            let term = self.journal.term_at(index).unwrap_or(0);
            self.send_append(node, Pos { term, index }, entries);
        }
        Ok(())
    }

    /// Answers the `get`s for which we know that nothing newer was settled before they came.
    fn read(&mut self) -> Result<()> {
        let settled = self.journal.settled();
        let mut ready: Vec<Ask> = Vec::new();
        let (mut sent_back, mut settled_at) = (Vec::new(), Vec::new());
        self.reads.retain_mut(|(index, ask)| {
            let is_ready = *index <= settled;
            if is_ready || self.ticked >= ask.until {
                let ask = Ask {
                    ops: std::mem::take(&mut ask.ops),
                    ..*ask
                };
                match is_ready {
                    true => ready.push(ask),
                    false => sent_back.push(ask.asker),
                }
            }
            !is_ready && self.ticked < ask.until
        });
        for asker in sent_back {
            self.answer(asker, Reply::Refused);
        }
        if let Role::Leader(lead) = &mut self.role {
            if settled >= lead.start {
                let beat = more_than_half(lead, self.me, lead.beat, |other| other.beat);
                let reads = std::mem::take(&mut lead.reads);
                for read in reads {
                    let is_ready = read.index.is_some_and(|index| index <= settled);
                    match read.ask.asker {
                        _ if read.beat > beat || !is_ready => lead.reads.push(read),
                        // It has all of it itself, or soon will.
                        Asker::Node { node, number } => {
                            settled_at.push(Asker::Node { node, number });
                        }
                        _ => ready.push(read.ask),
                    }
                }
            }
        }
        for asker in settled_at {
            self.answer(asker, Reply::SettledAt(settled));
        }
        for ask in ready {
            let (mut answers, mut bytes) = (Vec::new(), 0);
            for op in &ask.ops {
                let (Op::Get(key) | Op::Del(key) | Op::Put(key, ..) | Op::Swap(key, ..)) = op;
                let value = self.journal.get(key)?;
                bytes += value.iter().map(Vec::len).sum::<usize>();
                answers.push(value.map_or(Answer::Missing, Answer::Value));
                if bytes >= ANSWER_BYTES {
                    break;
                }
            }
            self.answer(ask.asker, Reply::Answers(answers));
        }
        Ok(())
    }
}

/// The highest number that more than half of the nodes have reached.
fn more_than_half(lead: &Lead, me: usize, mine: u64, reached: impl Fn(&Other) -> u64) -> u64 {
    let others = lead.others.iter().enumerate();
    let mut all: Vec<u64> = others
        .map(|(node, other)| if node == me { mine } else { reached(other) })
        .collect();
    all.sort_unstable();
    all[(all.len() - 1) / 2]
}
