//! The three parts of Lifeguard, first one member by hand, then whole groups.

use swim_lite::measure::*;
use swim_lite::node::{Body, Config, Id, Lifeguard, Message, Node, Out, State, Update};
use swim_lite::rng::Rng;

const NONE: Lifeguard = Lifeguard::NONE;

fn node(id: Id, n: u32, lifeguard: Lifeguard) -> Node {
    Node::new(id, 0..n, Config { lifeguard, ..Config::default() }, Rng(7), 0)
}

fn suspect(id: Id, by: Id) -> Update {
    Update { by, id, state: State::Suspect, incarnation: 0 }
}

fn tell(node: &mut Node, now: u64, from: Id, body: Body, gossip: Vec<Update>) -> Out {
    let mut out = Out::new();
    node.receive(now, Message { from, body, gossip }, &mut out);
    out
}

fn tick(node: &mut Node, now: u64) -> Out {
    let mut out = Out::new();
    node.tick(now, &mut out);
    out
}

/// A period that nobody answers, but for the nacks of `nacks` helpers. Gives the time until the next one ends.
fn bad_period(a: &mut Node, now: u64, nacks: usize) -> u64 {
    let Body::Ping { seq } = tick(a, now)[0].1.body else { panic!() };
    let ask = a.wake();
    let helpers: Vec<Id> = tick(a, ask).iter().map(|(to, _)| *to).collect();
    assert_eq!(helpers.len(), 3);
    for &h in &helpers[..nacks] {
        tell(a, ask + 1, h, Body::Nack { seq }, vec![]);
    }
    a.wake()
}

#[test]
fn a_helper_says_that_it_is_there_and_still_passes_a_late_ack_on() {
    let mut b = node(1, 5, Lifeguard { probe: true, ..NONE });
    tick(&mut b, 0);
    let Body::Ping { seq } = tell(&mut b, 10, 0, Body::PingReq { seq: 77, target: 2 }, vec![])[0].1.body else {
        panic!()
    };
    assert_eq!(b.wake(), 250, "80% of the timeout");
    let out = tick(&mut b, 250);
    assert_eq!((out.len(), out[0].0, &out[0].1.body), (1, 0, &Body::Nack { seq: 77 }));
    assert!(b.wake() > 250, "only once");
    assert_eq!(tell(&mut b, 290, 2, Body::Ack { seq }, vec![])[0].1.body, Body::Ack { seq: 77 });

    let mut plain = node(1, 5, NONE);
    tick(&mut plain, 0);
    tell(&mut plain, 10, 0, Body::PingReq { seq: 77, target: 2 }, vec![]);
    assert_eq!(plain.wake(), 300, "SWIM has no nack: this is its own probe");

    // An ack in time leaves nothing to say.
    let Body::Ping { seq } = tell(&mut b, 295, 0, Body::PingReq { seq: 78, target: 2 }, vec![])[0].1.body else {
        panic!()
    };
    tell(&mut b, 296, 2, Body::Ack { seq }, vec![]);
    assert!(tick(&mut b, 535).iter().all(|(_, m)| !matches!(m.body, Body::Nack { .. })));
}

#[test]
fn a_member_whose_probes_fail_takes_its_time() {
    // The period and the wait for an ack both grow. A helper that says nothing at all makes it worse.
    for (nacks, times) in [(3, 2), (2, 3), (0, 3)] {
        let mut a = node(0, 9, Lifeguard { probe: true, ..NONE });
        let end = bad_period(&mut a, 0, nacks);
        assert_eq!(end, 1000);
        let Body::Ping { seq } = tick(&mut a, end)[0].1.body else { panic!() };
        assert_eq!(a.wake(), end + 300 * times, "{nacks} nacks");
        tell(&mut a, end + 1, 1, Body::Ack { seq }, vec![]);
        assert_eq!(a.wake(), end + 1000 * times, "{nacks} nacks");
        // An answer makes it one better.
        tick(&mut a, end + 1000 * times);
        assert_eq!(a.wake(), end + 1000 * times + 300 * (times - 1));
    }
    let mut a = node(0, 9, NONE);
    let end = bad_period(&mut a, 0, 0);
    tick(&mut a, end);
    assert_eq!(a.wake(), 1300);
}

#[test]
fn its_doubt_in_itself_has_a_limit_and_a_suspicion_of_it_counts() {
    for (times, patience) in [(1, 2), (8, 9), (20, 9)] {
        let mut a = node(0, 200, Lifeguard { probe: true, ..NONE });
        for incarnation in 0..times {
            tell(&mut a, 0, 1, Body::Ack { seq: 99 }, vec![Update { incarnation, ..suspect(0, 1) }]);
        }
        tick(&mut a, 0);
        assert_eq!(a.wake(), 300 * patience, "suspected {times} times");
    }
}

#[test]
fn a_suspicion_is_long_until_others_share_it() {
    // 100 members: 5 * log10(100) = 10 s at the shortest and 6 times that at the longest.
    let on = Lifeguard { suspicion: true, ..NONE };
    let cases: [(Lifeguard, &[Id], u64); 6] = [
        (on, &[2], 60),
        (on, &[2, 2, 2], 60),
        (on, &[2, 3], 35),
        (on, &[2, 3, 4, 5], 10),
        (on, &[2, 3, 4, 5, 6, 7], 10),
        (NONE, &[2, 3], 10),
    ];
    for (lifeguard, by, seconds) in cases {
        let mut a = node(0, 100, lifeguard);
        for &by in by {
            tell(&mut a, 0, 3, Body::Ack { seq: 99 }, vec![suspect(1, by)]);
        }
        tick(&mut a, seconds * 1000 - 1);
        assert_eq!(a.state_of(1), Some(State::Suspect), "suspected by {by:?}");
        tick(&mut a, seconds * 1000);
        assert_eq!(a.state_of(1), Some(State::Faulty), "suspected by {by:?}");
    }
}

#[test]
fn only_the_same_suspicion_counts_as_sharing_it() {
    let old = Update { incarnation: 4, ..suspect(1, 3) };
    let alive = Update { by: 3, id: 1, state: State::Alive, incarnation: 5 };
    for other in [old, alive] {
        let mut a = node(0, 100, Lifeguard { suspicion: true, ..NONE });
        tell(&mut a, 0, 3, Body::Ack { seq: 99 }, vec![Update { incarnation: 5, ..suspect(1, 2) }, other]);
        tick(&mut a, 59_999);
        assert_eq!(a.state_of(1), Some(State::Suspect), "{other:?}");
    }
}

#[test]
fn it_passes_on_who_else_shares_a_suspicion_but_only_the_first_four() {
    let mut a = node(0, 100, Lifeguard { suspicion: true, ..NONE });
    let shared = (2..9).map(|by| suspect(1, by)).collect();
    let gossip = &tell(&mut a, 0, 3, Body::Ping { seq: 1 }, shared)[0].1.gossip;
    assert_eq!(gossip.iter().map(|u| u.by).collect::<Vec<_>>(), [2, 3, 4, 5]);
}

#[test]
fn a_group_too_small_to_agree_does_not_wait_for_it() {
    for (n, seconds) in [(4, 5), (5, 30)] {
        let mut a = node(0, n, Lifeguard { suspicion: true, ..NONE });
        tell(&mut a, 0, 2, Body::Ack { seq: 99 }, vec![suspect(1, 2)]);
        tick(&mut a, seconds * 1000 - 1);
        assert_eq!(a.state_of(1), Some(State::Suspect), "{n} members");
        tick(&mut a, seconds * 1000);
        assert_eq!(a.state_of(1), Some(State::Faulty), "{n} members");
    }
}

#[test]
fn a_suspect_hears_of_it_in_every_ping() {
    for (buddy, want) in [(true, true), (false, false)] {
        let mut a = node(0, 2, Lifeguard { buddy, ..NONE });
        tell(&mut a, 0, 1, Body::Ack { seq: 99 }, vec![suspect(1, 7)]);
        // Until the news has gone out as often as news does.
        for seq in 0..20 {
            tell(&mut a, 0, 1, Body::Ping { seq }, vec![]);
        }
        let ping = &tick(&mut a, 0)[0].1;
        assert_eq!(ping.gossip.contains(&suspect(1, 0)), want);
        assert!(tell(&mut a, 1, 1, Body::Ping { seq: 21 }, vec![])[0].1.gossip.is_empty(), "only in a ping");
    }
}

#[test]
fn slow_members_do_far_less_harm_with_all_three() {
    let harm = |lifeguard| slow_members(Config { lifeguard, ..Config::default() }, 16, 16_000, 64, 1);
    let ways = [NONE, Lifeguard { suspicion: true, ..NONE }, Lifeguard::ALL];
    let [none, suspicion, all] = rows(&ways, harm).try_into().unwrap();
    assert!(none.1.at_healthy > 1000 && none.1.anywhere > none.1.at_healthy, "{none:?}");
    assert!(suspicion.1.anywhere < none.1.anywhere / 2, "{suspicion:?}");
    assert!(all.1.anywhere < none.1.anywhere / 5, "{all:?} against {none:?}");
}

#[test]
fn a_crash_is_found_as_fast_with_all_three() {
    let median = |lifeguard| {
        let (mut first, mut all) = crash_times(lifeguard, 40);
        first.sort();
        all.sort();
        (first[20], all[20])
    };
    let [none, all] = [NONE, Lifeguard::ALL].map(median);
    assert!(all.0 < none.0 + 1_000 && all.1 < none.1 + 1_000, "{all:?} against {none:?}");
}

#[test]
fn a_helper_still_passes_on_an_answer_that_a_patient_member_waits_for() {
    let mut a = node(0, 5, Lifeguard { probe: true, ..NONE });
    let ping = tell(&mut a, 0, 1, Body::PingReq { seq: 7, target: 2 }, vec![]).remove(0).1;
    let Body::Ping { seq } = ping.body else { panic!("{ping:?}") };
    for second in 0..5 {
        tick(&mut a, second * 1000);
    }
    let out = tell(&mut a, 4_500, 2, Body::Ack { seq }, vec![]);
    assert!(out.iter().any(|(to, m)| *to == 1 && m.body == Body::Ack { seq: 7 }), "{out:?}");
}
