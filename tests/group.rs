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
        8 => (1..400u16).prop_map(GroupAct::Run),
        4 => (400..4000u16).prop_map(GroupAct::Run),
        24 => (node.clone(), ops).prop_map(|(node, ops)| GroupAct::Ask { node, ops }),
        3 => (node.clone(), any::<bool>()).prop_map(|(node, power)| GroupAct::Stop { node, power }),
        5 => node.clone().prop_map(GroupAct::Start),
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
        acts in prop::collection::vec(act(), 1..80),
    ) {
        let mut group = Group::new(nodes, seed);
        group.slow = slow;
        group.rough = true;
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
