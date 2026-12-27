//! One member, by hand: messages in, messages out.

use swim_lite::node::{Body, Config, Event, Id, Message, Node, Out, State, Update};
use swim_lite::rng::Rng;

fn update(id: Id, state: State, incarnation: u32) -> Update {
    Update { by: 2, id, state, incarnation }
}

fn node(id: Id, n: u32) -> Node {
    Node::new(id, 0..n, Config::default(), Rng(7), 0)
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

#[test]
fn which_news_overrides_which() {
    use State::*;
    // (new, old, for the incarnations: older, same, newer)
    for (new, old, want) in [
        (Alive, Alive, [false, false, true]),
        (Alive, Suspect, [false, false, true]),
        (Alive, Faulty, [false, false, true]),
        (Suspect, Alive, [false, true, true]),
        (Suspect, Suspect, [false, false, true]),
        (Suspect, Faulty, [false, false, true]),
        (Faulty, Alive, [false, true, true]),
        (Faulty, Suspect, [false, true, true]),
        (Faulty, Faulty, [false, false, true]),
    ] {
        let got = [4, 5, 6].map(|i| update(1, new, i).overrides(&update(1, old, 5)));
        assert_eq!(got, want, "{new:?} over {old:?}");
    }
}

#[test]
fn asks_others_when_there_is_no_ack_and_believes_them() {
    let mut a = node(0, 5);
    let out = tick(&mut a, 0);
    let [(target, Message { body: Body::Ping { seq }, .. })] = out[..] else { panic!("{out:?}") };
    assert_eq!(a.wake(), 300);
    let asked = tick(&mut a, 300);
    let mut helpers: Vec<Id> = asked.iter().map(|(to, _)| *to).collect();
    helpers.sort();
    let others: Vec<Id> = (1..5).filter(|&i| i != target).collect();
    assert_eq!(helpers, others);
    assert!(asked.iter().all(|(_, m)| m.body == Body::PingReq { seq, target }));
    assert_eq!(a.wake(), 1000);

    // The helper pings under its own number, and passes the ack on under the asker's.
    let mut b = node(helpers[0], 5);
    let ping = tell(&mut b, 310, 0, Body::PingReq { seq, target }, vec![]);
    let [(to, Message { body: Body::Ping { seq: own }, .. })] = ping[..] else { panic!("{ping:?}") };
    assert_eq!(to, target);
    let ack = tell(&mut b, 320, target, Body::Ack { seq: own }, vec![]);
    assert_eq!((ack[0].0, &ack[0].1.body), (0, &Body::Ack { seq }));
    assert!(tell(&mut b, 321, target, Body::Ack { seq: own }, vec![]).is_empty());

    tell(&mut a, 330, helpers[0], Body::Ack { seq }, vec![]);
    tick(&mut a, 1000);
    assert_eq!(a.events, [Event::Probed { target, answered: true }]);
}

#[test]
fn an_ack_of_an_earlier_period_does_not_count() {
    let mut a = node(0, 2);
    let first = tick(&mut a, 0);
    let Body::Ping { seq } = first[0].1.body else { panic!() };
    tick(&mut a, 1000);
    tell(&mut a, 1001, 1, Body::Ack { seq }, vec![]);
    tick(&mut a, 2000);
    assert!(a.events.ends_with(&[Event::Probed { target: 1, answered: false }]), "{:?}", a.events);
}

#[test]
fn a_suspect_becomes_faulty_after_the_timeout_unless_it_objects() {
    // 5 * log10(100) periods.
    let suspicion = vec![update(1, State::Suspect, 0)];
    let mut a = node(0, 100);
    tell(&mut a, 0, 2, Body::Ack { seq: 99 }, suspicion.clone());
    tick(&mut a, 9_999);
    assert_eq!(a.state_of(1), Some(State::Suspect));
    tick(&mut a, 10_000);
    assert_eq!(a.state_of(1), Some(State::Faulty));

    let mut b = node(0, 100);
    tell(&mut b, 0, 2, Body::Ack { seq: 99 }, suspicion.clone());
    tell(&mut b, 500, 2, Body::Ack { seq: 99 }, vec![update(1, State::Alive, 0)]);
    assert_eq!(b.state_of(1), Some(State::Suspect));
    tell(&mut b, 9_000, 2, Body::Ack { seq: 99 }, vec![update(1, State::Alive, 1)]);
    tick(&mut b, 10_000);
    assert_eq!(b.state_of(1), Some(State::Alive));
    let gossip = &tell(&mut b, 10_001, 2, Body::Ping { seq: 1 }, vec![])[0].1.gossip;
    assert_eq!(gossip[..], [update(1, State::Alive, 1)], "the suspicion is no longer passed on");

    // In a small group log10 would leave less than the 5 periods.
    let mut c = node(0, 2);
    tell(&mut c, 0, 1, Body::Ack { seq: 99 }, suspicion);
    tick(&mut c, 4_999);
    assert_eq!(c.state_of(1), Some(State::Suspect));
    tick(&mut c, 5_000);
    assert_eq!(c.state_of(1), Some(State::Faulty));
}

#[test]
fn a_helper_still_helps_when_its_own_period_ends() {
    let mut b = node(1, 5);
    tick(&mut b, 0);
    let ping = tell(&mut b, 990, 0, Body::PingReq { seq: 77, target: 2 }, vec![]);
    let Body::Ping { seq } = ping[0].1.body else { panic!() };
    tick(&mut b, 1000);
    assert_eq!(tell(&mut b, 1010, 2, Body::Ack { seq }, vec![])[0].1.body, Body::Ack { seq: 77 });
}

#[test]
fn newcomers_do_not_change_who_was_probed_in_this_round() {
    let mut a = node(0, 10);
    let mut probed = Vec::new();
    for period in 0.. {
        if period == 5 {
            let newcomers = (10..40).map(|id| update(id, State::Alive, 0)).collect();
            tell(&mut a, 4_500, 1, Body::Ack { seq: 99 }, newcomers);
        }
        let (target, ping) = tick(&mut a, period * 1000).remove(0);
        if probed.contains(&target) {
            break; // a new round
        }
        probed.push(target);
        let Body::Ping { seq } = ping.body else { panic!() };
        tell(&mut a, period * 1000 + 1, target, Body::Ack { seq }, vec![]);
    }
    assert!((1..10).all(|old| probed.contains(&old)), "{probed:?}");
}

#[test]
fn a_member_objects_to_news_of_its_end() {
    for state in [State::Suspect, State::Faulty] {
        let mut a = node(0, 5);
        let out = tell(&mut a, 0, 1, Body::Ping { seq: 1 }, vec![update(0, state, 3)]);
        let objection = Update { by: 0, ..update(0, State::Alive, 4) };
        assert_eq!(out[0].1.gossip, [objection]);
        // News about an earlier life needs no answer.
        let out = tell(&mut a, 1, 1, Body::Ping { seq: 2 }, vec![update(0, state, 2)]);
        assert_eq!(out[0].1.gossip, [objection]);
    }
}

#[test]
fn news_goes_out_a_limited_number_of_times_and_the_freshest_first() {
    let mut a = node(0, 8);
    let news: Vec<Update> = (1..8).map(|id| update(id, State::Alive, 1)).collect();
    let first = tell(&mut a, 0, 1, Body::Ping { seq: 1 }, news);
    assert_eq!(first[0].1.gossip.len(), 6);
    let second = tell(&mut a, 0, 1, Body::Ping { seq: 2 }, vec![]);
    assert_eq!(second[0].1.gossip[0].id, 7, "the one that has not gone out yet");
    let mut sent = [0; 8];
    for u in first.iter().chain(&second).flat_map(|(_, m)| &m.gossip) {
        sent[u.id as usize] += 1;
    }
    for seq in 3..100 {
        for u in &tell(&mut a, 0, 1, Body::Ping { seq }, vec![])[0].1.gossip {
            sent[u.id as usize] += 1;
        }
    }
    assert_eq!(sent, [0, 9, 9, 9, 9, 9, 9, 9], "3 * log2(8) times each");
}

#[test]
fn a_member_that_knows_nobody_waits() {
    let mut a = node(0, 1);
    assert!(tick(&mut a, 0).is_empty());
    assert_eq!(a.wake(), 1000);
}
