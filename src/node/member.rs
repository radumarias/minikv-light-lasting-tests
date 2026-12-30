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
//!
//! # No write comes late
//!
//! A write that got `retry` may happen, but not after a later one: otherwise an old value could come back
//! long after the script asked again. In the leader's list it has its place already. On the way to the
//! leader it is only good for this term, and for a short time by the leader's clock. The `retry` comes
//! when that time is over.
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

use std::collections::{BTreeMap, VecDeque};

use crate::error::{Error, Result};
use crate::folder::Folder;
use crate::node::journal::{Entry, Journal, Pos, Promise, Update, Vote, What, Who};
use crate::node::message::{Answer, Body, Message, Op, Reply};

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
const FORWARD: Clock = 1000;
const FORWARD_IS_OVER: Clock = 1250;
/// When the leader has a write and it still isn't settled after so long, the answer is `retry`.
const WRITE: Clock = 3000;
const FORWARDED_WRITE: Clock = 3500;
/// No line waits longer for its answer than this.
pub const LONGEST: Clock = 6000;
const HELLO: Clock = 300;
/// A new node waits so long for an answer of all the others, once it has enough of them.
const ALL: Clock = 4000;
/// So long after something became settled, the disk says so too.
const SAVE: Clock = 1000;
/// Without a leader for so long, it is worth a message.
const SILENCE: Clock = 5000;
/// About so many bytes of values are read for one answer.
const ANSWER_BYTES: usize = 1 << 20;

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
}

struct Forwarded {
    ask: Ask,
    sent: Clock,
    to: usize,
    term: u64,
}

struct Welcomed {
    my_id: u64,
    sure: bool,
    group: u64,
    term: u64,
    last: Pos,
}

enum Role {
    Follower,
    Candidate { trial: bool, yes: Vec<bool> },
    Leader(Lead),
}

struct Lead {
    /// The number of its first entry.
    start: u64,
    /// Counts the times it asked whether it is still the leader.
    beat: u64,
    beat_at: Clock,
    beat_now: bool,
    others: Vec<Other>,
    /// Not in the list yet.
    staged: Vec<Ask>,
    /// In the list, but not settled.
    writes: VecDeque<Unsettled>,
    /// Each one waits for the answers to a beat.
    reads: Vec<(u64, Ask)>,
}

struct Unsettled {
    asker: Asker,
    since: Clock,
    first: u64,
    last: u64,
}

/// What a leader knows of another node.
#[derive(Clone, Default)]
struct Other {
    /// Its list is like ours up to here.
    same: u64,
    /// The next entry to send.
    next: u64,
    /// Entries are on their way, sent at this beat.
    sent: Option<u64>,
    /// It doesn't know that its list is like ours, so it has to hear that even if there is nothing new.
    doubts: bool,
    beat: u64,
    heard: Clock,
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
    /// What the leader's clock said, and when we heard it.
    leader_clock: Option<(Clock, Clock)>,
    /// Our list is like the leader's up to here.
    same: u64,
    /// When this node loses its patience.
    patience: Clock,
    ticked: Clock,
    saved: Clock,
    links: Vec<bool>,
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
    next_number: u64,
    works_since: Clock,
    said_silence: bool,
    said_group: bool,
    out: Vec<Out>,
    /// About so many bytes are sent to another node at once. (The tests set it lower.)
    pub append_bytes: usize,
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
            leader_clock: None,
            same: 0,
            patience: 0,
            ticked: now,
            saved: now,
            links: vec![false; nodes],
            welcomes: (0..nodes).map(|_| None).collect(),
            hello_at: now,
            enough_since: None,
            lost: false,
            stuck_since: None,
            held: VecDeque::new(),
            forwarded: BTreeMap::new(),
            next_number,
            works_since: now,
            said_silence: false,
            said_group: false,
            out: Vec::new(),
            append_bytes: 512 << 10,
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
        Ok(())
    }

    /// Something came from this node, even if it isn't a whole message yet.
    pub fn heard(&mut self, now: Clock, node: usize) {
        if self.leader == Some(node) && self.leader_heard < now {
            self.leader_heard = now;
            self.be_patient(now);
        }
    }

    /// The way to another node works now, or it doesn't any more.
    pub fn link(&mut self, node: usize, works: bool) {
        self.links[node] = works;
        if let Role::Leader(lead) = &mut self.role {
            lead.others[node].sent = None;
        }
    }

    /// A client of this node wants this, since `since`: only writes, or only `get`s.
    pub fn ask(&mut self, number: u64, ops: Vec<Op>, since: Clock) {
        self.held.push_back(Ask {
            asker: Asker::Here(number),
            ops,
            since,
        });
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
            Asker::Here(_) => self.held.push_back(ask),
            asker => self.answer(asker, Reply::Refused),
        }
    }

    pub fn message(&mut self, now: Clock, message: Message) -> Result<()> {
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
                    } if *mine == trial && yes && term == asked => {
                        got[from] = true;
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
                let (yes, index) = match self.obey(now, from, term)? {
                    true => self.append(before, settled, &entries)?,
                    false => (false, 0),
                };
                let term = self.term();
                self.send(
                    from,
                    Body::Appended {
                        term,
                        beat,
                        yes,
                        index,
                    },
                );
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
                index,
            } => {
                let last = self.journal.last().index;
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
                }
            }
            Body::Beaten { term, beat, index } => {
                if let Some(other) = self.other(now, from, term, beat) {
                    // It heard this beat, but not the entries that we sent before it.
                    if other.sent.is_some_and(|sent| sent < beat) {
                        other.sent = None;
                    }
                    other.doubts |= index < other.same;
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
                };
                let gets = ask.ops.iter().filter(|op| op.is_get()).count();
                let good = !ask.ops.is_empty() && (gets == 0 || gets == ask.ops.len());
                if good && self.is_leader() && term == self.term() && now <= until {
                    self.take(ask);
                } else {
                    self.answer(ask.asker, Reply::Refused);
                }
            }
            Body::Done { number, reply } => {
                if let Some(Forwarded { ask, .. }) = self.forwarded.remove(&number) {
                    match reply {
                        Reply::Refused => self.held.push_back(ask),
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
        if let Role::Leader(lead) = std::mem::replace(&mut self.role, Role::Follower) {
            for ask in lead.staged {
                self.give_back(ask);
            }
            for (_, ask) in lead.reads {
                self.give_back(ask);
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
        }
        self.leader_heard = now;
        self.be_patient(now);
        Ok(true)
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
        if pause > PATIENCE / 2 {
            // This program was held up itself. What the others said meanwhile may still be on its way.
            self.leader_heard += pause;
            self.patience = self.patience.max(now + PATIENCE / 2);
            if let Role::Leader(lead) = &mut self.role {
                for other in &mut lead.others {
                    other.heard = (other.heard + pause).min(now);
                }
            }
        }

        if !self.who.sure {
            self.make_sure(now)?;
        } else if let Role::Leader(lead) = &mut self.role {
            lead.beat_now |= now >= lead.beat_at + BEAT;
            let there = lead.others.iter().filter(|o| now < o.heard + ALONE);
            let there = 1 + there.count();
            let late = |write: &Unsettled| now >= write.since + WRITE;
            let mut over = Vec::new();
            while lead.writes.front().is_some_and(late) {
                over.extend(lead.writes.pop_front().map(|write| write.asker));
            }
            let (late, reads): (Vec<_>, _) = std::mem::take(&mut lead.reads)
                .into_iter()
                .partition(|(_, ask)| now >= ask.since + HOLD);
            lead.reads = reads;
            over.extend(late.iter().map(|(_, ask)| ask.asker));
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

        let over = |f: &Forwarded| {
            let gone = Some(f.to) != self.leader || f.term != self.term() || !self.links[f.to];
            let late = if gone {
                FORWARD_IS_OVER
            } else {
                FORWARDED_WRITE
            };
            now >= f.sent + late
        };
        let over: Vec<u64> = self
            .forwarded
            .iter()
            .filter(|(_, f)| over(f))
            .map(|(number, _)| *number)
            .collect();
        for number in over {
            let forwarded = self.forwarded.remove(&number).unwrap();
            self.answer(forwarded.ask.asker, Reply::Unknown);
        }

        let news = self.journal.settled_is_news() || self.who_is_news;
        if !news {
            self.saved = now;
        } else if now >= self.saved + SAVE {
            self.write(None, None)?;
        }
        self.watch(now);
        Ok(())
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
        let mut yes = vec![false; self.nodes];
        yes[self.me] = true;
        self.role = Role::Candidate { trial, yes };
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
        let Role::Candidate { trial, yes } = &self.role else {
            return Ok(());
        };
        if !self.enough(yes.iter().filter(|yes| **yes).count()) {
            return Ok(());
        }
        if *trial {
            return self.stand(now, false);
        }
        let entry = Entry {
            term: self.term(),
            what: What::Start(self.who.id),
        };
        let start = self.journal.last().index + 1;
        self.write(None, Some((start, &[entry])))?;
        self.leader = Some(self.me);
        self.role = Role::Leader(Lead {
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
            staged: Vec::new(),
            writes: VecDeque::new(),
            reads: Vec::new(),
        });
        Ok(())
    }

    /// As the leader: this will be done here.
    fn take(&mut self, ask: Ask) {
        let Role::Leader(lead) = &mut self.role else {
            return self.give_back(ask);
        };
        if ask.ops[0].is_get() {
            lead.beat_now = true;
            lead.reads.push((lead.beat + 1, ask));
        } else {
            lead.staged.push(ask);
        }
    }

    /// Does what has gathered since the last time.
    pub fn round(&mut self, now: Clock) -> Result<()> {
        self.pass_on(now);
        self.write_staged()?;
        self.settle();
        self.send_entries()?;
        if let Role::Leader(lead) = &mut self.role {
            if std::mem::take(&mut lead.beat_now) {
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
        }
        self.read()
    }

    /// The lines that wait here go to the leader.
    fn pass_on(&mut self, now: Clock) {
        for ask in std::mem::take(&mut self.held) {
            if now >= ask.since + HOLD {
                self.answer(ask.asker, Reply::Refused);
            } else if self.is_leader() {
                self.take(ask);
            } else if let (Some(to), Some((clock, heard))) = (self.leader, self.leader_clock) {
                if !self.links[to] {
                    self.held.push_back(ask);
                    continue;
                }
                let number = self.next_number;
                self.next_number = number.wrapping_add(1);
                let term = self.term();
                self.send(
                    to,
                    Body::Forward {
                        term,
                        number,
                        until: clock + (now - heard) + FORWARD,
                        ops: ask.ops.clone(),
                    },
                );
                let sent = now;
                let forwarded = Forwarded {
                    ask,
                    sent,
                    to,
                    term,
                };
                self.forwarded.insert(number, forwarded);
            } else {
                self.held.push_back(ask);
            }
        }
    }

    fn write_staged(&mut self) -> Result<()> {
        let term = self.term();
        let Role::Leader(lead) = &mut self.role else {
            return Ok(());
        };
        let staged = std::mem::take(&mut lead.staged);
        if staged.is_empty() {
            return Ok(());
        }
        let first = self.journal.last().index + 1;
        let mut entries = Vec::new();
        for Ask { asker, ops, since } in staged {
            let start = first + entries.len() as u64;
            entries.extend(ops.into_iter().map(|op| Entry {
                term,
                what: match op {
                    Op::Put(key, value) => What::Put(key, value),
                    Op::Del(key) => What::Del(key),
                    Op::Get(_) => unreachable!("they are kept apart"),
                },
            }));
            lead.writes.push_back(Unsettled {
                asker,
                since,
                first: start,
                last: first + entries.len() as u64 - 1,
            });
        }
        self.write(None, Some((first, &entries)))
    }

    /// As the leader: what more than half of the nodes have on their disks is settled.
    fn settle(&mut self) {
        let Role::Leader(lead) = &mut self.role else {
            return;
        };
        let last = self.journal.last().index;
        let index = more_than_half(lead, self.me, last, |other| other.same);
        if index < lead.start.max(self.journal.settled() + 1) {
            return;
        }
        self.journal.settle(index);
        let mut done = Vec::new();
        while lead.writes.front().is_some_and(|write| write.last <= index) {
            done.extend(lead.writes.pop_front());
        }
        for Unsettled {
            asker, first, last, ..
        } in done
        {
            let numbers = first..=last;
            let answers = numbers.map(|index| Answer::Ok(self.journal.writes_up_to(index)));
            let answers = Reply::Answers(answers.collect());
            self.answer(asker, answers);
        }
    }

    fn send_entries(&mut self) -> Result<()> {
        for node in self.others() {
            let Role::Leader(lead) = &mut self.role else {
                return Ok(());
            };
            let other = &mut lead.others[node];
            let news = other.doubts || other.next <= self.journal.last().index;
            if other.sent.is_some() || !self.links[node] || !news {
                continue;
            }
            other.doubts = false;
            other.sent = Some(lead.beat);
            let (beat, index) = (lead.beat, other.next - 1);
            let entries = self.journal.entries(index + 1, self.append_bytes)?;
            let term = self.journal.term_at(index).unwrap_or(0);
            let body = Body::Append {
                term: self.term(),
                beat,
                before: Pos { term, index },
                settled: self.journal.settled(),
                entries,
            };
            self.send(node, body);
        }
        Ok(())
    }

    /// Answers the `get`s for which we know that we were still the leader after they came.
    fn read(&mut self) -> Result<()> {
        let Role::Leader(lead) = &mut self.role else {
            return Ok(());
        };
        if self.journal.settled() < lead.start {
            return Ok(());
        }
        let beat = more_than_half(lead, self.me, lead.beat, |other| other.beat);
        let (ready, reads) = std::mem::take(&mut lead.reads)
            .into_iter()
            .partition(|(needs, _)| *needs <= beat);
        lead.reads = reads;
        let ready: Vec<(u64, Ask)> = ready;
        for (_, ask) in ready {
            let (mut answers, mut bytes) = (Vec::new(), 0);
            for op in &ask.ops {
                let (Op::Get(key) | Op::Del(key) | Op::Put(key, _)) = op;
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
