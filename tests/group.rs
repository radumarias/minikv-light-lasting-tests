//! A group of nodes in memory. Time, the network and the disks are simulated, so every kind of trouble
//! can come at every moment.

use minikv::node::member::Member;
use minikv::node::message::{Answer, Op, Reply};
use minikv_testkit::group::{Group, GroupAct};
use minikv_testkit::Trouble;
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
                group.run(4000);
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
        group.run(4000);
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
            group.run(4000);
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
    for seed in 0..60 {
        let mut group = working(3, seed);
        let leader = group.leader().unwrap();
        let other = (leader + 1) % 3;
        group.run(300);
        group.slow = 1000;
        let first = group.ask(other, put("milk", "old"));
        group.run(30);
        group.slow = 5;
        group.set_way(other, leader, false);
        group.run_until(|group| group.heard(first).is_some());
        group.insist(&[leader], put("milk", "new"));
        group.run(3000);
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
        group.run(4000);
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
