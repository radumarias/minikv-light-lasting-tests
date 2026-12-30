//! A group of nodes in memory. Time, the network and the disks are simulated, so every kind of trouble
//! can come at every moment.

use minikv::node::journal::{Entry, Pos, What};
use minikv::node::member::{Limits, Member};
use minikv::node::message::{Answer, Body, Message, Op, Reply, Sent};
use minikv_testkit::group::{Group, GroupAct};
use minikv_testkit::{Sim, Trouble};
use proptest::prelude::*;

fn act() -> impl Strategy<Value = GroupAct> {
    let node = 0..7usize;
    let trouble = prop_oneof![
        Just(Trouble::Stop),
        Just(Trouble::Stop),
        Just(Trouble::Fail),
        Just(Trouble::Full)
    ];
    let ops = prop::collection::vec((0..3u8, 0..10u8), 1..4);
    prop_oneof![
        8 => (1..40u16).prop_map(GroupAct::Run),
        8 => (1..400u16).prop_map(GroupAct::Run),
        4 => (400..4000u16).prop_map(GroupAct::Run),
        24 => (node.clone(), ops).prop_map(|(node, ops)| GroupAct::Ask { node, ops }),
        3 => (node.clone(), any::<bool>()).prop_map(|(node, power)| GroupAct::Stop { node, power }),
        5 => node.clone().prop_map(GroupAct::Start),
        4 => node.clone().prop_map(GroupAct::Stand),
        2 => (node.clone(), node.clone(), any::<bool>())
            .prop_map(|(from, to, works)| GroupAct::Way { from, to, works }),
        2 => node.clone().prop_map(GroupAct::Alone),
        3 => Just(GroupAct::AllWays),
        3 => (node.clone(), 0..12usize, trouble, any::<usize>(), any::<bool>()).prop_map(
            |(node, after, what, part, power)| GroupAct::Trouble { node, after, what, part, power }
        ),
        2 => (node.clone(), prop_oneof![Just(0u16), Just(300), Just(1000), Just(1900), Just(3000)])
            .prop_map(|(node, time)| GroupAct::Disk { node, time }),
        1 => node.prop_map(GroupAct::Lose),
    ]
}

/// Mostly 3 nodes.
fn nodes() -> impl Strategy<Value = usize> {
    prop_oneof![6 => Just(3usize), 2 => Just(5usize), 1 => Just(2usize), 1 => Just(4usize), 1 => Just(1usize)]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 3000, ..ProptestConfig::default() })]

    #[test]
    fn all_answers_fit_one_order(
        nodes in nodes(),
        seed in any::<u64>(),
        slow in prop_oneof![Just(5usize), Just(80), Just(600)],
        small in any::<bool>(),
        acts in prop::collection::vec(act(), 1..100),
    ) {
        let mut group = Group::new(nodes, seed);
        group.slow = slow;
        group.rough = true;
        group.small = small;
        group.start_all();
        for act in &acts {
            group.act(act);
        }
        group.check();
    }
}

fn put(key: &str, value: &str) -> Vec<Op> {
    vec![Op::Put(key.into(), value.into())]
}

fn get(key: &str) -> Vec<Op> {
    vec![Op::Get(key.into())]
}

fn value(value: &str) -> Vec<Answer> {
    vec![Answer::Value(value.into())]
}

fn working(nodes: usize, seed: u64) -> Group {
    let mut group = Group::new(nodes, seed);
    group.start_all();
    assert_eq!(group.insist(&[0], put("milk", "2")), [Answer::Ok(1)]);
    group
}

#[test]
fn the_example_with_every_node_that_dies() {
    for seed in 0..30 {
        let mut group = working(3, seed);
        let first = seed as usize % 3;
        group.stop(first, true);
        let others = [(first + 1) % 3, (first + 2) % 3];
        assert_eq!(group.insist(&others[..1], get("milk")), value("2"));
        assert_eq!(group.insist(&others[1..], get("milk")), value("2"));
        assert!(matches!(
            group.insist(&others, put("milk", "3"))[..],
            [Answer::Ok(_)]
        ));
        group.start(first);
        group.stop(others[0], true);
        // The one that was away has caught up, or does it now.
        assert_eq!(group.insist(&[first], get("milk")), value("3"));
        group.check();
    }
}

#[test]
fn it_works_with_just_more_than_half() {
    for nodes in 1..=7 {
        for seed in 0..5 {
            // Also from the first start on.
            let mut group = Group::new(nodes, seed);
            let there: Vec<usize> = (0..nodes / 2 + 1)
                .map(|i| (i + seed as usize) % nodes)
                .collect();
            there.iter().for_each(|node| group.start(*node));
            assert!(matches!(
                group.insist(&there, put("a", "1"))[..],
                [Answer::Ok(_)]
            ));
            for node in &there {
                assert_eq!(group.insist(&[*node], get("a")), value("1"));
            }
            // One of the first ones goes and one that was never there comes.
            if nodes > there.len() {
                let new = (0..nodes).find(|node| !there.contains(node)).unwrap();
                group.stop(there[0], false);
                group.start(new);
                assert_eq!(group.insist(&[new], get("a")), value("1"));
            }
            group.check();
        }
    }
}

#[test]
fn half_of_the_nodes_say_nothing_but_retry() {
    for nodes in 2..=7 {
        let mut group = working(nodes, nodes as u64);
        for node in 0..nodes - nodes / 2 {
            group.stop(node, false);
        }
        for ops in [get("milk"), put("milk", "3")] {
            for node in nodes - nodes / 2..nodes {
                let place = group.ask(node, ops.clone());
                group.run(6000);
                let heard = group.heard(place);
                assert!(matches!(heard, Some(Reply::Unknown | Reply::Refused)));
            }
        }
        group.check();
    }
}

#[test]
fn a_cut_off_leader_gives_no_old_answers() {
    for seed in 0..30 {
        let mut group = working(3, seed);
        let old = group.leader().unwrap();
        group.alone(old);
        // At once, before it can notice.
        let write = group.ask(old, put("milk", "never heard of"));
        let read = group.ask(old, get("milk"));
        let others = [(old + 1) % 3, (old + 2) % 3];
        assert!(matches!(
            group.insist(&others, put("milk", "3"))[..],
            [Answer::Ok(_)]
        ));
        group.run(6000);
        for place in [write, read] {
            assert!(!matches!(
                group.heard(place),
                Some(Reply::Answers(_)) | None
            ));
        }
        group.all_ways();
        assert_eq!(group.insist(&[old], get("milk")), value("3"));
        group.check();
    }
}

#[test]
fn a_lost_folder_fills_again() {
    for nodes in 2..=5 {
        for seed in 0..10 {
            let mut group = working(nodes, seed);
            let lost = seed as usize % nodes;
            group.lose(lost);
            group.start(lost);
            assert_eq!(group.insist(&[lost], get("milk")), value("2"));
            group.run(3000);
            // Now it counts again: enough of the others may go.
            for i in 1..nodes.div_ceil(2) {
                group.stop((lost + i) % nodes, true);
            }
            assert_eq!(group.insist(&[lost], get("milk")), value("2"));
            group.check();
        }
    }
}

/// Node 2 missed a write. The other one that has it is away, and node 1 has lost it with its folder. If
/// these two worked together, the write would be gone without a word.
#[test]
fn a_lost_folder_waits_for_all_others() {
    for seed in 0..30 {
        let mut group = working(3, seed);
        group.run(1000);
        group.alone(2);
        assert!(matches!(
            group.insist(&[0, 1], put("milk", "3"))[..],
            [Answer::Ok(_)]
        ));
        group.stop(0, true);
        group.lose(1);
        group.all_ways();
        group.start(1);
        group.run(15_000);
        assert!(!group.member(1).is_some_and(Member::is_sure));
        for node in [1, 2] {
            let place = group.ask(node, get("milk"));
            group.run(6000);
            assert!(!matches!(
                group.heard(place),
                Some(Reply::Answers(_)) | None
            ));
        }
        assert!(group.said(1).iter().any(|what| what.contains("empty")));
        group.start(0);
        assert_eq!(group.insist(&[1], get("milk")), value("3"));
        assert_eq!(group.insist(&[2], get("milk")), value("3"));
        group.check();
    }
}

/// The node with the empty folder must remember which list it has to get back, also if it is stopped
/// before it has it.
#[test]
fn a_lost_folder_is_no_help_for_an_old_list() {
    for seed in 0..30 {
        let mut group = working(3, seed);
        group.run(1000);
        group.alone(2);
        assert!(matches!(
            group.insist(&[0, 1], put("milk", "3"))[..],
            [Answer::Ok(_)]
        ));
        group.lose(1);
        group.all_ways();
        group.start(1);
        while !group.member(1).is_some_and(Member::is_sure) {
            group.run(1);
        }
        let empty = !group.member(1).is_some_and(Member::has_all);
        group.stop(0, true);
        group.stop(1, true);
        group.start(1);
        let place = group.ask(1, get("milk"));
        group.run(8000);
        let two = matches!(group.heard(place), Some(Reply::Answers(a)) if *a == value("2"));
        assert!(!two, "the write is forgotten (empty: {empty})");
        group.start(0);
        assert_eq!(group.insist(&[2], get("milk")), value("3"));
        group.check();
    }
}

/// Two folders are lost while the third node is away. Nobody can notice that, but the two groups that
/// are there now must not get mixed.
#[test]
fn two_groups_stay_apart() {
    let mut group = working(3, 1);
    group.run(2000);
    group.stop(0, false);
    group.lose(1);
    group.lose(2);
    group.forget_settled();
    group.start(1);
    group.start(2);
    assert!(matches!(
        group.insist(&[1, 2], put("bread", "1"))[..],
        [Answer::Ok(_)]
    ));
    group.run(2000);
    group.start(0);
    let place = group.ask(0, get("milk"));
    group.run(8000);
    assert!(!matches!(
        group.heard(place),
        Some(Reply::Answers(_)) | None
    ));
    assert!(group
        .said(0)
        .iter()
        .any(|what| what.contains("another group")));
    assert_eq!(group.insist(&[1], get("milk")), [Answer::Missing]);
}

/// What a script sends one after the other keeps its order, also when the first got `retry`.
#[test]
fn a_write_that_got_retry_does_not_come_late() {
    for seed in 0..60 {
        let mut group = working(3, seed);
        let leader = group.leader().unwrap();
        let other = (leader + 1) % 3;
        // Everything takes long, so the leader hears of the first write only after the retry.
        group.slow = 2500;
        let first = group.ask(other, put("milk", "old"));
        while group.heard(first).is_none() {
            group.run(1);
        }
        group.slow = 5;
        group.insist(&[leader, other], put("milk", "new"));
        group.run(5000);
        assert_eq!(group.insist(&[other], get("milk")), value("new"));
        group.check();
    }
}

/// What a node was told of another one, it still knows after a power cut.
#[test]
fn a_node_that_was_seen_once_is_remembered() {
    for seed in 0..30 {
        let mut group = Group::new(3, seed);
        group.start(0);
        group.start(2);
        group.insist(&[0, 2], put("a", "1"));
        group.run(2000);
        group.start(1);
        group.run_until(|group| group.member(1).is_some_and(Member::is_sure));
        group.stop(0, true);
        group.stop(2, true);
        group.lose(1);
        (0..3).for_each(|node| group.start(node));
        assert_eq!(group.insist(&[1], get("a")), value("1"));
        assert!(group.said(1).iter().any(|what| what.contains("empty")));
        group.check();
    }
}

/// The way to the leader breaks while a write is on it. The write arrives all the same, but not after the
/// client was told `retry` and has gone on.
#[test]
fn a_write_on_a_broken_way_does_not_come_late() {
    for seed in 0..120 {
        let mut group = working(3, seed);
        let leader = group.leader().unwrap();
        let other = (leader + 1) % 3;
        group.run(300);
        // On its way for longer than the client waits, or not.
        group.slow = if seed % 2 == 0 { 1000 } else { 9000 };
        let first = group.ask(other, put("milk", "old"));
        group.run(30);
        group.slow = 5;
        group.set_way(other, leader, false);
        group.run_until(|group| group.heard(first).is_some());
        group.insist(&[leader], put("milk", "new"));
        group.run(9000);
        group.all_ways();
        assert_eq!(group.insist(&[other], get("milk")), value("new"));
        group.check();
    }
}

/// More than half of the nodes have an entry of an older term, but it can still be replaced: nobody may
/// take it for settled. (This is the case in figure 8 of the paper about Raft.)
#[test]
fn an_old_entry_is_not_settled_by_counting() {
    for seed in 0..40 {
        let mut group = Group::new(5, seed);
        group.small = true;
        group.start_all();
        group.insist(&[0], put("milk", "2"));
        // The first time its term may be too low.
        let lead = |group: &mut Group, node: usize| {
            for step in 0.. {
                match group.member(node).is_some_and(Member::is_leader) {
                    true => return,
                    false if step % 30 == 0 => group.act(&GroupAct::Stand(node)),
                    false => group.run(1),
                }
            }
        };
        lead(&mut group, 0);
        group.run(1000);
        // Only node 1 gets this one.
        (2..5).for_each(|node| group.set_way(0, node, false));
        let last = group.member(0).unwrap().journal().last().index;
        group.ask(0, put("milk", "3"));
        group.run_until(|group| group.member(1).unwrap().journal().last().index > last);
        group.stop(0, false);
        // Node 4 is the leader for a moment, but nobody hears of what it begins.
        group.all_ways();
        lead(&mut group, 4);
        group.drop_letters();
        group.stop(4, false);
        // Node 0 is the leader again and sends the old one to the others.
        group.start(0);
        lead(&mut group, 0);
        group.slow = 300;
        group.run_until(|group| group.member(0).unwrap().journal().settled() > last);
        group.slow = 5;
        group.drop_letters();
        group.stop(0, false);
        // If the old one was settled too early, node 4 replaces it now, and the nodes say so.
        group.start(4);
        for _ in 0..10 {
            group.act(&GroupAct::Stand(4));
            group.run(50);
        }
        group.check();
    }
}

/// Then nobody can know what is missing. They say so and answer nothing.
#[test]
fn two_lost_folders_are_too_many() {
    let mut group = working(3, 1);
    group.lose(1);
    group.lose(2);
    group.start(1);
    group.start(2);
    group.run(15_000);
    for node in 0..3 {
        let place = group.ask(node, get("milk"));
        group.run(6000);
        assert!(!matches!(
            group.heard(place),
            Some(Reply::Answers(_)) | None
        ));
    }
    let said = group
        .said(1)
        .iter()
        .filter(|what| what.contains("empty folder too"));
    assert_eq!(said.count(), 1);
}

/// It has got back as much as another node has that missed the last writes, but not all. If it led the group
/// now, or helped the other one to, these writes would be gone.
#[test]
fn a_lost_folder_does_not_lead_too_early() {
    for seed in 0..60 {
        let mut group = Group::new(3, seed);
        group.small = true;
        group.start_all();
        for i in 0..5 {
            group.insist(&[0], put("milk", &i.to_string()));
        }
        group.run(1000);
        group.alone(2);
        for i in 5..40 {
            group.insist(&[0, 1], put("milk", &i.to_string()));
        }
        let old = group.member(2).unwrap().journal().last().index;
        group.lose(1);
        group.all_ways();
        group.start(1);
        group.run_until(|group| group.member(1).is_some_and(Member::is_sure));
        // Node 2 still hears nothing of node 0.
        group.set_way(0, 2, false);
        group.run_until(|group| group.member(1).unwrap().journal().last().index >= old + 3);
        group.stop(0, true);
        for _ in 0..3 {
            let place = group.ask(1, get("milk"));
            group.run(5000);
            if let Some(Reply::Answers(answers)) = group.heard(place) {
                assert_eq!(*answers, value("39"));
            }
        }
        group.check();
    }
}

/// Something that it said before it lost its folder arrives when it is back already.
#[test]
fn a_late_message_from_before_the_folder_was_lost() {
    for seed in 0..40 {
        let mut group = working(3, seed);
        let node = (group.leader().unwrap() + 1) % 3;
        group.slow = 3000;
        group.run(1000);
        group.lose(node);
        group.slow = 5;
        group.start(node);
        group.run_until(|group| group.member(node).is_some_and(Member::is_sure));
        for i in 0..30 {
            let place = group.ask(node, put("milk", &format!("{i}")));
            group.run_until(|group| group.heard(place).is_some());
            // It hears that this is settled, though nothing new comes after it.
            group.run_until(|group| {
                let journal = group.member(node).unwrap().journal();
                journal.settled() == journal.last().index
            });
        }
        group.check();
    }
}

/// The leader loses its folder, and what it said as the leader still arrives when it is back.
#[test]
fn a_late_message_of_a_leader_that_lost_its_folder() {
    for seed in 0..400 {
        let mut group = Group::new(2, seed);
        group.start_all();
        group.run_until(|group| group.leader().is_some());
        (group.slow, group.rough) = (600, true);
        group.run(seed);
        if let Some(leader) = group.leader() {
            group.lose(leader);
            group.start(leader);
            group.run_until(|group| group.member(leader).is_some_and(Member::is_sure));
            group.ask(1 - leader, put("milk", "2"));
        }
        group.check();
    }
}

/// Each write to the disk takes long, for the leader or for all nodes. If the leader's disk is too slow, it
/// gives its place to another node. That costs a `retry` for some.
#[test]
fn a_slow_disk() {
    for (all, disk_time, clients) in [
        (false, 900, 4),
        (false, 700, 20),
        (false, 1300, 20),
        (false, 1600, 6),
        (false, 1700, 20),
        (false, 1900, 6),
        (false, 2200, 12),
        (false, 2600, 6),
        (false, 4000, 6),
        (true, 300, 6),
        (true, 700, 6),
        (true, 700, 30),
    ] {
        let mut group = working(3, disk_time);
        let leader = group.leader().unwrap();
        for node in 0..3 {
            if all || node == leader {
                group.set_disk_time(node, disk_time);
            }
        }
        let line = |k: usize, n: usize| match k % 2 {
            0 => Op::Put(format!("k{k}").into(), format!("{k}.{n}").into()),
            _ => Op::Get(b"milk".into()),
        };
        let start = group.history.all.len();
        let longest = group.longest_wait(clients, 60_000, line);
        // Some lines wait for seven writes, one after the other, if all disks are slow.
        let limit = 2 * disk_time * if all { 7 } else { 5 };
        let case = format!("{all} {disk_time} {clients}: {longest}");
        assert!(longest < limit.min(10_000), "{case}");
        let asked = &group.history.all[start..];
        if disk_time < 1500 {
            for asked in asked {
                let heard = asked.heard.as_ref().map(|(_, reply)| reply);
                assert!(matches!(heard, Some(Reply::Answers(_)) | None), "{asked:?}");
            }
        } else {
            // Then the group is as quick as without this node.
            assert!(asked.len() > 1000, "{case}, {} lines", asked.len());
        }
        for node in 0..3 {
            group.set_disk_time(node, 0);
        }
        group.check();
    }
}

/// Two of three nodes are left, and one of them has a slow disk. Both are needed for everything.
#[test]
fn a_slow_disk_with_one_node_off() {
    for disk_time in [500, 900, 1300, 1500, 1700, 1900] {
        for (leader_dies, clients) in [(true, 2), (true, 6), (false, 2), (false, 6)] {
            for seed in 0..6 {
                let mut group = working(3, seed);
                let leader = group.leader().unwrap();
                let (off, slow) = match leader_dies {
                    true => (leader, (leader + 1) % 3),
                    false => ((leader + 1) % 3, leader),
                };
                group.set_disk_time(slow, disk_time);
                group.stop(off, false);
                let line = |k: usize, n: usize| match k % 2 {
                    0 => Op::Put(format!("k{k}").into(), format!("{k}.{n}").into()),
                    _ => Op::Get(b"milk".into()),
                };
                let longest = group.longest_wait(clients, 40_000, line);
                // One round at the disk after the other. A new leader needs one more, for the vote.
                let limit = match leader_dies {
                    true => 2500 + 6 * disk_time,
                    false => 500 + 4 * disk_time,
                };
                let case = format!("{disk_time} {leader_dies} {clients} {seed}: {longest}");
                assert!(longest < limit, "{case}");
                group.set_disk_time(slow, 0);
                group.check();
            }
        }
    }
}

/// Node 0 of three without the others. The test says what they say.
struct Single {
    member: Member<Sim>,
    now: u64,
}

impl Single {
    fn new() -> Single {
        let member = Member::open(Sim::default(), 0, "a:1,b:1,c:1", 1, 1).unwrap();
        let mut single = Single { member, now: 1 };
        for from in [1, 2] {
            let (term, last) = (0, Pos::default());
            single.hear(from, 1, Body::Welcome { term, last });
        }
        single.round();
        assert!(single.member.is_sure());
        single
    }

    /// It came at `came`, and there is time for it now.
    fn hear(&mut self, from: usize, came: u64, body: Body) {
        let message = Message {
            from,
            known: vec![self.member.journal().who().id, 11, 12],
            id: 10 + from as u64,
            sure: true,
            group: 0,
            body,
        };
        self.member.message(self.now, came, message).unwrap();
    }

    fn round(&mut self) {
        self.member.tick(self.now).unwrap();
        self.member.round(self.now).unwrap();
        self.member.save(self.now).unwrap();
    }

    fn leader() -> Single {
        let mut single = Single::new();
        // It loses its patience.
        while single.now < 4000 {
            single.now += 100;
            single.round();
        }
        for trial in [true, false] {
            let (term, yes) = (1, true);
            single.hear(1, 4000, Body::Vote { trial, term, yes });
        }
        single.round();
        assert!(single.member.is_leader());
        single
    }

    fn forward(&mut self, number: u64, until: u64, came: u64, op: Op) {
        let (term, ops) = (1, vec![op]);
        let body = Body::Forward {
            term,
            number,
            until,
            ops,
        };
        self.hear(1, came, body);
    }

    /// The keys of the writes in its list.
    fn keys(&self) -> Vec<Vec<u8>> {
        let entries = self.member.journal().entries(1, usize::MAX).unwrap();
        let key = |entry: Entry| match entry.what {
            What::Start(_) => None,
            What::Put(key, _) | What::Del(key) => Some(key),
        };
        entries.into_iter().filter_map(key).collect()
    }
}

/// In the same round, the old leader sends entries and there is a new one. What the old one sent says
/// nothing about the list of the new one.
#[test]
fn entries_of_the_leader_before() {
    let mut node = Single::new();
    let entry = |term, what| Sent::New(Entry { term, what });
    let append = Body::Append {
        term: 1,
        beat: 1,
        before: Pos::default(),
        settled: 0,
        entries: vec![
            entry(1, What::Start(11)),
            entry(1, What::Put(b"milk".to_vec(), b"wrong".to_vec())),
        ],
    };
    node.hear(1, 1, append);
    let beat = |beat| Body::Beat {
        term: 2,
        beat,
        settled: 2,
        clock: 1,
    };
    node.hear(2, 1, beat(1));
    node.round();
    node.hear(2, 1, beat(2));
    assert_eq!(node.member.journal().settled(), 0);
}

/// Lines that came in time while the leader was busy are done, though it is late now. Whoever sent them may
/// have got `retry` meanwhile and have asked again, so what came later stays behind them, big or small.
#[test]
fn lines_that_came_while_the_leader_was_busy() {
    let big = |key: &str| Op::Put(key.into(), vec![b'x'; 100_000]);
    let small = |key: &str| Op::Put(key.into(), b"1".to_vec());
    let mut node = Single::leader();
    node.now = 9000;
    node.forward(1, 6000, 5000, big("a"));
    node.forward(2, 6000, 5900, small("b"));
    // Too late when it came.
    node.forward(3, 6000, 6001, small("late"));
    node.forward(4, 9500, 8000, small("c"));
    node.round();
    assert_eq!(node.keys(), [b"a", b"b", b"c"]);
}

/// If something newer was there before it, it was held up on its way, and nobody knows for how long.
#[test]
fn a_line_that_was_overtaken() {
    let line = |key: &str| Op::Put(key.into(), b"1".to_vec());
    for by_a_client in [false, true] {
        let mut node = Single::leader();
        node.now = 9000;
        match by_a_client {
            true => node.member.ask(1, vec![line("new")], 8000),
            false => node.forward(1, 9500, 8000, line("new")),
        }
        node.forward(2, 6000, 5000, line("old"));
        node.round();
        assert_eq!(node.keys(), [b"new"]);
    }
}

/// The leader's disk hangs. Whoever got `retry` there asks another node, which doesn't send the line to the
/// old leader any more.
#[test]
fn a_hanging_disk_costs_only_one_retry() {
    for seed in 0..40 {
        let mut group = working(3, seed);
        let leader = group.leader().unwrap();
        group.run(300);
        group.set_disk_time(leader, 10_000);
        group.ask(leader, put("milk", "1"));
        group.run(100);
        // The leader hears of this one only when its disk goes on.
        let late = group.ask(leader, put("milk", "2"));
        group.run_until(|group| group.heard(late).is_some());
        let start = group.now;
        group.insist(&[(leader + 1) % 3], put("milk", "3"));
        assert!(group.now < start + 3000, "{}", group.now - start);
        group.set_disk_time(leader, 0);
        group.run(20_000);
        assert_eq!(group.insist(&[leader], get("milk")), value("3"));
        group.check();
    }
}

/// A big line that was passed on waits at the leader for its turn, for so long that the client got `retry`
/// and has sent a small one, which goes first. The big one must not come behind it.
#[test]
fn a_big_line_that_waits_does_not_come_late() {
    let mut late = 0;
    for seed in 0..40 {
        let mut group = Group::new(3, seed);
        group.limits = Some(Limits {
            append: 1000,
            unsettled: 1000,
            big: 100,
            forward: 5000,
        });
        group.start_all();
        group.insist(&[0], put("milk", "1"));
        group.run(500);
        let leader = group.leader().unwrap();
        let other = (leader + 1) % 3;
        (0..3).for_each(|n| group.set_disk_time(n, 700));
        // Each of them is as much as the list takes at once.
        for i in 0..4 {
            for node in [leader, other] {
                group.ask(node, put(&format!("k{i}"), &"x".repeat(1200)));
            }
        }
        let old = group.ask(other, put("milk", &"old".repeat(400)));
        group.run(300);
        group.set_way(other, leader, false);
        group.run_until(|group| group.heard(old).is_some());
        if group.leader() != Some(leader) || matches!(group.heard(old), Some(Reply::Answers(_))) {
            continue;
        }
        group.insist(&[leader, 3 - leader - other], put("milk", "new"));
        group.all_ways();
        (0..3).for_each(|n| group.set_disk_time(n, 0));
        group.run(12000);
        let now = group.insist(&[leader], get("milk"));
        if now != value("new") {
            late += 1;
        }
    }
    assert_eq!(late, 0);
}

/// 50 clients with big values, and a network that carries 12 MB each second from every node. To be quick,
/// everything here is a hundred times smaller.
#[test]
fn more_work_than_the_network_can_do_at_once() {
    for kind in ["put", "get", "both"] {
        let mut group = Group::new(3, 7);
        group.limits = Some(Limits {
            append: 5_200,
            unsettled: 21_000,
            big: 160,
            forward: 10_400,
        });
        group.start_all();
        group.insist(&[0], put("big", &"x".repeat(10_000)));
        group.rate = Some(120);
        let line = |k: usize, n: usize| match (kind, k % 2) {
            ("get", _) | ("both", 0) => Op::Get(b"big".into()),
            _ => Op::Put(
                format!("k{k}").into(),
                format!("{k}.{n}.{}", "y".repeat(10_000)).into(),
            ),
        };
        let longest = group.longest_wait(50, 20_000, line);
        assert!(longest < 9000, "{kind}: {longest}");
        // Whoever has only a small line doesn't have to wait for all of that.
        let small = |k: usize, n: usize| match k {
            0 => Op::Put(b"small".into(), format!("small{n}").into()),
            _ => line(k, n + 10_000),
        };
        let start = group.history.all.len();
        group.longest_wait(50, 10_000, small);
        let done = group.history.all[start..].iter().filter(|asked| {
            matches!(&asked.ops[0], Op::Put(key, _) if key == b"small") && asked.heard.is_some()
        });
        assert!(done.count() > 10, "{kind}: a small line waits too long");
        group.rate = None;
        group.check();
    }
}
