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
        2 => (node.clone(), -3000..3000i16)
            .prop_map(|(node, ahead)| GroupAct::Clock { node, ahead }),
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
    vec![Op::Put(key.into(), value.into(), None)]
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

fn swap(key: &str, old: &str, new: &str) -> Vec<Op> {
    vec![Op::Swap(key.into(), old.into(), new.into())]
}

/// The user's example: ten clients want the same seat at the same moment, and now and then a node dies.
#[test]
fn only_one_swap_wins() {
    let mut heard = 0;
    for seed in 0..200 {
        let mut group = working(3, seed);
        group.insist(&[0], put("seat", "free"));
        group.slow = [5, 80, 300][seed as usize % 3];
        let names: Vec<String> = (0..10).map(|i| format!("name{i}")).collect();
        let ask = |(i, name): (usize, &String)| group.ask(i % 3, swap("seat", "free", name));
        let places: Vec<usize> = names.iter().enumerate().map(ask).collect();
        if seed % 4 > 0 {
            group.run(seed * 7 % 500);
            group.stop(group.leader().unwrap_or(0), seed % 4 == 1);
        }
        group.run(12_000);
        let (mut winner, mut lost) = (None, 0);
        for (name, place) in names.iter().zip(places) {
            match group.heard(place) {
                Some(Reply::Answers(answers)) => match answers[0] {
                    Answer::Ok(_) => assert_eq!(winner.replace(name), None, "two have won"),
                    Answer::No => lost += 1,
                    _ => panic!("{answers:?}"),
                },
                _ => assert!(seed % 4 > 0, "a retry without a reason"),
            }
        }
        (0..3).for_each(|node| group.start(node));
        let there = group.insist(&[seed as usize % 3], get("seat"));
        match winner {
            Some(name) => assert_eq!(there, value(name)),
            None => assert!(lost == 0 || there != value("free")),
        }
        heard += winner.is_some() as usize;
        group.check();
    }
    assert!(heard > 100, "{heard}");
}

/// The old leader doesn't know what the others have done meanwhile. And the write that would make it a `no`
/// is only in its own list, so it is gone later.
#[test]
fn a_cut_off_leader_says_no_no() {
    for seed in 0..30 {
        let mut group = working(3, seed);
        group.insist(&[0], put("seat", "taken"));
        let old = group.leader().unwrap();
        group.run(300);
        group.alone(old);
        let others = [(old + 1) % 3, (old + 2) % 3];
        group.insist(&others[..1], put("seat", "free"));
        let mut asked = vec![group.ask(old, swap("seat", "free", "a"))];
        asked.push(group.ask(old, put("bread", "lost")));
        asked.push(group.ask(old, swap("bread", "1", "2")));
        group.run(8000);
        for place in asked {
            let heard = group.heard(place);
            assert!(
                !matches!(heard, Some(Reply::Answers(_)) | None),
                "{heard:?}"
            );
        }
        group.all_ways();
        let done = group.insist(&[old], swap("seat", "free", "a"));
        assert!(matches!(done[..], [Answer::Ok(_)]));
        assert_eq!(
            group.insist(&[old], swap("bread", "lost", "1")),
            [Answer::No]
        );
        group.check();
    }
}

/// The value is another one only because of a write that isn't settled, and gets lost with the leader. So
/// nobody may hear of it, though more than half of the others say that this is still the leader.
#[test]
fn a_no_waits_for_what_made_it_one() {
    for seed in 0..40 {
        let mut group = working(5, seed);
        group.insist(&[0], put("seat", "free"));
        group.run(300);
        let first = group.leader().unwrap();
        let second = (first + 1) % 5;
        let big = put("seat", &"x".repeat(10_000));
        let mut leader = first;
        if seed % 2 == 0 {
            // The write is from the leader before, and only the new one has it too.
            (2..5).for_each(|i| group.set_way(first, (first + i) % 5, false));
            let last = group.member(first).unwrap().journal().last().index;
            group.ask(first, big);
            group.run_until(|group| group.member(second).unwrap().journal().last().index > last);
            group.stop(first, true);
            group.all_ways();
            // From now on it takes 10 seconds until another one has it.
            group.rate = Some(1);
            while !group.member(second).unwrap().is_leader() {
                group.act(&GroupAct::Stand(second));
                group.run(30);
            }
            leader = second;
        } else {
            group.rate = Some(1);
            group.ask(leader, big);
            group.run(50);
        }
        let place = group.ask(leader, swap("seat", "free", "a"));
        group.run(1000);
        assert!(group.member(leader).unwrap().is_leader());
        assert_eq!(group.heard(place), None);
        group.stop(leader, true);
        group.drop_letters();
        group.rate = None;
        let done = group.insist(&[(leader + 1) % 5], swap("seat", "free", "b"));
        assert!(matches!(done[..], [Answer::Ok(_)]));
        group.check();
    }
}

/// The leader's program is held up, here by its disk. Meanwhile the others have a new leader. The old one must
/// not say `no` because of what it knew before.
#[test]
fn a_leader_that_was_held_up_says_no_wrong_no() {
    let mut tried = 0;
    for seed in 0..40 {
        let mut group = working(3, seed);
        group.insist(&[0], put("seat", "taken"));
        let old = group.leader().unwrap();
        group.set_disk_time(old, 1900);
        group.run_until(|group| !group.member(old).unwrap().journal().settled_is_news());
        group.alone(old);
        let start = group.now;
        group.insist(&[(old + 1) % 3], put("seat", "free"));
        if group.now - start > 3500 {
            continue;
        }
        tried += 1;
        let place = group.ask(old, swap("seat", "free", "a"));
        group.set_disk_time(old, 0);
        group.run(6000);
        let no = Reply::Answers(vec![Answer::No]);
        assert_ne!(group.heard(place), Some(&no), "seed {seed}");
        group.all_ways();
        group.check();
    }
    assert!(tried > 10, "{tried}");
}

/// The leader forgets the keys whose newest write is settled, but no others.
#[test]
fn many_keys_and_a_write_that_is_not_settled() {
    for seed in 0..20 {
        let mut group = Group::new(3, seed);
        group.limits = Some(Limits {
            append: 100_000,
            unsettled: 100_000,
            big: 1000,
            forward: 100_000,
            keys: 10,
        });
        group.start_all();
        group.insist(&[0], put("seat", "free"));
        let leader = group.leader().unwrap();
        group.insist(&[leader], swap("milk", "x", "y"));
        // While these become settled, the next one is in the list already.
        group.run(1000);
        group.slow = 300;
        let many = (0..100).map(|i| Op::Put(format!("k{i}").into(), b"1".to_vec(), None));
        group.ask(leader, many.collect());
        group.run(25);
        let end = group.member(leader).unwrap().journal().last().index;
        group.ask(leader, put("seat", "ann"));
        let journal = |group: &Group| {
            let journal = group.member(leader).unwrap().journal();
            (journal.settled(), journal.last().index)
        };
        group.run_until(|group| journal(group).0 >= end);
        assert_eq!(journal(&group), (end, end + 1), "too early or too late");
        let first = group.ask(leader, swap("seat", "free", "bob"));
        let second = group.ask(leader, swap("seat", "ann", "cem"));
        group.run(3000);
        let no = Reply::Answers(vec![Answer::No]);
        assert_eq!(group.heard(first), Some(&no));
        let done = group.heard(second);
        assert!(matches!(done, Some(Reply::Answers(a)) if matches!(a[..], [Answer::Ok(_)])));
        group.check();
    }
}

/// Lines that are sent together: each one sees what those in front of it did. The big new values come back
/// from the leader only as a number, and that has to be the right one, also behind a `no`.
#[test]
fn swaps_that_are_sent_together() {
    for seed in 0..12 {
        let mut group = Group::new(3, seed);
        group.limits = Some(Limits {
            append: 1000,
            unsettled: 10_000,
            big: 100,
            forward: 50_000,
            keys: 1000,
        });
        group.start_all();
        group.insist(&[0], put("a", "0"));
        let big = |n: u8| n.to_string().repeat(300);
        let ops = [
            swap("a", "1", "x"),
            swap("a", "0", &big(1)),
            swap("a", "0", &big(2)),
            swap("a", &big(2), &big(3)),
            swap("a", &big(1), &big(4)),
            swap("b", "", &big(5)),
            vec![Op::Del(b"a".to_vec())],
            swap("a", &big(4), &big(6)),
            put("a", &big(7)),
            swap("a", &big(7), &big(8)),
        ];
        let node = seed as usize % 3;
        let answers = group.insist(&[node], ops.concat());
        let done: Vec<bool> = answers.iter().map(|a| matches!(a, Answer::Ok(_))).collect();
        let (yes, no) = (true, false);
        assert_eq!(done, [no, yes, no, no, yes, no, yes, no, yes, yes]);
        assert_eq!(group.insist(&[node], get("a")), value(&big(8)));
        // Nothing of it is in the list twice or missing.
        assert_eq!(group.check().len(), 6);
    }
}

/// Many ask for something that isn't there. That is no work for the disk, and nobody waits long.
#[test]
fn nothing_but_no() {
    let mut group = working(3, 5);
    let last = group.member(0).unwrap().journal().last();
    let longest = group.longest_wait(30, 20_000, |_, _| swap("milk", "3", "4").remove(0));
    assert!(longest < 500, "{longest}");
    assert_eq!(group.member(0).unwrap().journal().last(), last);
    let no = |asked: &&minikv_testkit::group::Asked| matches!(&asked.heard, Some((_, Reply::Answers(a))) if a[..] == [Answer::No]);
    assert!(group.history.all.iter().filter(no).count() > 1000);
    group.check();
}

fn put_for(key: &str, value: &str, seconds: u64) -> Vec<Op> {
    vec![Op::Put(key.into(), value.into(), Some(seconds))]
}

/// Clocks that differ by up to 6 seconds. As soon as anybody says that the key has ended, it is gone for all
/// of them, whoever leads then, whatever is restarted, and also if all clocks go back.
#[test]
fn a_key_that_has_ended_is_gone_for_everybody() {
    let mut early = 0;
    for seed in 0..60 {
        let mut group = working(3, seed);
        let ahead = |i: u64| (seed * 7919 + i * 2741) as i64 % 6000 - 3000;
        (0..3).for_each(|node| group.set_clock(node, ahead(node as u64)));
        group.insist(&[0], put_for("lock", "anna", 5));
        let start = group.now;
        // Another node leads now and then.
        let mut turn = 0;
        let ended = |group: &mut Group, turn: usize| match seed % 2 {
            0 => group.insist(&[turn % 3], get("lock")) == [Answer::Missing],
            _ => {
                let answers = group.insist(&[turn % 3], swap("lock", "bert", "carl"));
                assert_eq!(answers, [Answer::No]);
                // That says nothing yet, but this does.
                group.insist(&[(turn + 1) % 3], get("lock")) == [Answer::Missing]
            }
        };
        while !ended(&mut group, turn) {
            turn += 1;
            group.run(100);
            if turn % 8 == 0 {
                group.act(&GroupAct::Stand(turn / 8 % 3));
            }
        }
        let time = group.now - start;
        assert!((1000..12_000).contains(&time), "{time}");
        early += (time < 5000) as usize;
        for round in 0..3 {
            let leader = group.leader().unwrap_or(round);
            (0..3).for_each(|node| group.set_clock(node, -20_000));
            group.stop(leader, round % 2 == 0);
            for node in [(leader + 1) % 3, (leader + 2) % 3] {
                assert_eq!(group.insist(&[node], get("lock")), [Answer::Missing]);
                let done = group.insist(&[node], swap("lock", "anna", "bert"));
                assert_eq!(done, [Answer::No]);
            }
            group.start(leader);
            assert_eq!(group.insist(&[leader], get("lock")), [Answer::Missing]);
        }
        group.check();
    }
    assert!((5..55).contains(&early), "{early}");
}

/// The write is on its way for longer than the key has to live. It ends in time all the same.
#[test]
fn a_key_that_ends_before_its_put_is_settled() {
    for seed in 0..20 {
        let mut group = working(3, seed);
        let leader = group.leader().unwrap();
        (0..3)
            .filter(|n| *n != leader)
            .for_each(|n| group.set_disk_time(n, 1500));
        group.ask(leader, put_for("lock", "anna", 1));
        group.run(1500);
        let place = match seed % 2 {
            0 => group.ask(leader, get("lock")),
            _ => group.ask(leader, swap("lock", "anna", "bert")),
        };
        group.run_until(|group| group.heard(place).is_some());
        let right = [Answer::Missing, Answer::No][seed as usize % 2].clone();
        assert_eq!(
            group.heard(place),
            Some(&Reply::Answers(vec![right])),
            "{seed}"
        );
        (0..3).for_each(|n| group.set_disk_time(n, 0));
        group.check();
    }
}

/// The user's example: the lock can be taken over in time, and not afterwards, whichever node is asked.
#[test]
fn a_swap_of_a_key_with_an_end() {
    for seed in 0..30 {
        let node = seed as usize % 3;
        let mut group = working(3, seed);
        group.insist(&[0], put_for("lock", "anna", 30));
        group.insist(&[0], put_for("other", "anna", 30));
        group.run(27_000);
        assert_eq!(group.insist(&[node], get("other")), value("anna"));
        let done = group.insist(&[node], swap("lock", "anna", "bert"));
        assert!(matches!(done[..], [Answer::Ok(_)]));
        group.run(3500);
        assert_eq!(
            group.insist(&[node], swap("other", "anna", "bert")),
            [Answer::No]
        );
        assert_eq!(group.insist(&[node], get("other")), [Answer::Missing]);
        // The new value has no end.
        group.run(60_000);
        assert_eq!(group.insist(&[node], get("lock")), value("bert"));
        group.check();
    }
}

/// Lines that are sent together, with ends in between. The last `put` counts.
#[test]
fn the_last_put_says_when_a_key_ends() {
    for seed in 0..20 {
        let node = seed as usize % 3;
        let mut group = working(3, seed);
        group.insist(&[node], put_for("old", "1", 1));
        group.run(1100);
        let ops = [
            put_for("a", "1", 2),
            put("a", "2"),
            put("b", "1"),
            put_for("b", "2", 2),
            put_for("c", "1", 100),
            swap("c", "1", "2"),
            // This one has ended, and nobody has noticed yet.
            swap("old", "1", "2"),
            put("old", "3"),
            swap("old", "3", "4"),
            put_for("d", "1", 1_000_000_000),
        ];
        let answers = group.insist(&[node], ops.concat());
        let done: Vec<bool> = answers.iter().map(|a| matches!(a, Answer::Ok(_))).collect();
        let (yes, no) = (true, false);
        assert_eq!(done, [yes, yes, yes, yes, yes, yes, no, yes, yes, yes]);
        assert_eq!(group.insist(&[node], get("b")), value("2"));
        group.run(200_000);
        for (key, expected) in [("a", "2"), ("c", "2"), ("old", "4"), ("d", "1")] {
            assert_eq!(group.insist(&[(node + 1) % 3], get(key)), value(expected));
        }
        assert_eq!(group.insist(&[node], get("b")), [Answer::Missing]);
        group.check();
    }
}

/// Nobody asks for them any more. They must not stay in the memory of the nodes, and those without an end
/// stay. That is little work: the disk isn't needed when nothing has ended.
#[test]
fn keys_that_have_ended_go_by_themselves() {
    let mut group = working(3, 3);
    for part in 0..30 {
        let ops = (0..100).map(|i| {
            let seconds = [Some(1), Some(5), None][i % 3];
            Op::Put(format!("{part}.{i}").into(), b"x".to_vec(), seconds)
        });
        group.insist(&[part % 3], ops.collect());
    }
    group.run(25_000);
    let last = group.member(0).unwrap().journal().last();
    group.insist(&[0], put_for("later", "x", 1000));
    group.run(1000);
    for node in 0..3 {
        // `milk` is there too.
        assert_eq!(
            group.member(node).unwrap().journal().keys(),
            1 + 30 * 33 + 1
        );
    }
    group.run(20_000);
    let now = group.member(0).unwrap().journal().last();
    assert_eq!(now.index, last.index + 1);
    group.check();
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
            0 => Op::Put(format!("k{k}").into(), format!("{k}.{n}").into(), None),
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

/// Two of three nodes are left, and one of them has a slow disk. Both are needed for everything. Now and then
/// a line just misses a round and gets `retry` for that, so not every group is quick.
#[test]
fn a_slow_disk_with_one_node_off() {
    std::thread::scope(|scope| {
        for disk_time in [500, 900, 1300, 1500, 1700, 1900] {
            scope.spawn(move || slow_disk_with_one_node_off(disk_time));
        }
    });
}

fn slow_disk_with_one_node_off(disk_time: u64) {
    const SEEDS: u64 = 20;
    for (leader_dies, clients) in [(true, 2), (true, 6), (false, 2), (false, 6)] {
        let mut slow_ones = 0;
        for seed in 0..SEEDS {
            let mut group = working(3, seed);
            let leader = group.leader().unwrap();
            let (off, slow) = match leader_dies {
                true => (leader, (leader + 1) % 3),
                false => ((leader + 1) % 3, leader),
            };
            group.set_disk_time(slow, disk_time);
            group.stop(off, false);
            let line = |k: usize, n: usize| match k % 2 {
                0 => Op::Put(format!("k{k}").into(), format!("{k}.{n}").into(), None),
                _ => Op::Get(b"milk".into()),
            };
            let longest = group.longest_wait(clients, 40_000, line);
            // One round at the disk after the other. A new leader needs one more, for the vote.
            let (limit, most) = match leader_dies {
                true => (2500 + 6 * disk_time, 2500 + 10 * disk_time),
                false => (500 + 4 * disk_time, 500 + 4 * disk_time),
            };
            let case = format!("{disk_time} {leader_dies} {clients} {seed}: {longest}");
            assert!(longest < most, "{case}");
            slow_ones += (longest >= limit) as u64;
            group.set_disk_time(slow, 0);
            group.check();
        }
        let case = format!("{disk_time} {leader_dies} {clients}: {slow_ones} of {SEEDS}");
        assert!(slow_ones * 5 <= SEEDS, "{case}");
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
            What::Put(key, ..) | What::Del(key) => Some(key),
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
            entry(1, What::Put(b"milk".to_vec(), b"wrong".to_vec(), None)),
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
    let big = |key: &str| Op::Put(key.into(), vec![b'x'; 100_000], None);
    let small = |key: &str| Op::Put(key.into(), b"1".to_vec(), None);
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
    let line = |key: &str| Op::Put(key.into(), b"1".to_vec(), None);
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
            keys: 1000,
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
            keys: 1000,
        });
        group.start_all();
        group.insist(&[0], put("big", &"x".repeat(10_000)));
        group.rate = Some(120);
        let line = |k: usize, n: usize| match (kind, k % 2) {
            ("get", _) | ("both", 0) => Op::Get(b"big".into()),
            _ => Op::Put(
                format!("k{k}").into(),
                format!("{k}.{n}.{}", "y".repeat(10_000)).into(),
                None,
            ),
        };
        let longest = group.longest_wait(50, 20_000, line);
        assert!(longest < 9000, "{kind}: {longest}");
        // Whoever has only a small line doesn't have to wait for all of that.
        let small = |k: usize, n: usize| match k {
            0 => Op::Put(b"small".into(), format!("small{n}").into(), None),
            _ => line(k, n + 10_000),
        };
        let start = group.history.all.len();
        group.longest_wait(50, 10_000, small);
        let done = group.history.all[start..].iter().filter(|asked| {
            matches!(&asked.ops[0], Op::Put(key, ..) if key == b"small") && asked.heard.is_some()
        });
        assert!(done.count() > 10, "{kind}: a small line waits too long");
        group.rate = None;
        group.check();
    }
}
