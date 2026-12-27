//! Whole groups on the simulated network.

use std::collections::BTreeMap;
use swim_lite::measure::*;
use swim_lite::node::{Config, Event, State};
use swim_lite::sim::{Network, Sim};

const LOSSY: Network = Network { loss: 0.1, delay: (1, 20) };

fn close(got: f64, want: f64, by: f64) {
    assert!((got - want).abs() <= by, "{got} is not within {by} of {want}");
}

#[test]
fn everyone_learns_of_a_crash_and_of_nothing_else() {
    for n in [2, 3, 8, 64] {
        let mut sim = Sim::new(n, Config::default(), LOSSY, u64::from(n), false);
        sim.run(5_000);
        sim.crash(1);
        sim.run(60_000);
        assert_eq!(sim.believers(1, State::Faulty), n as usize - 1, "{n} members");
        for id in sim.up() {
            assert_eq!(sim.believers(id, State::Faulty), 0, "{n} members, about {id}");
        }
    }
}

#[test]
fn without_loss_nobody_is_ever_suspected() {
    let mut sim = Sim::new(50, Config::default(), Network::default(), 1, false);
    sim.run(200_000);
    assert!(sim.log.len() > 9_000);
    assert!(sim.log.iter().all(|(_, _, e)| matches!(e, Event::Probed { answered: true, .. })));
}

#[test]
fn the_same_seed_gives_the_same_run() {
    let run = |seed| {
        let mut sim = Sim::new(20, Config::default(), LOSSY, seed, false);
        sim.run(30_000);
        (sim.log, sim.messages)
    };
    assert_eq!(run(1), run(1));
    assert_ne!(run(1), run(2));
}

#[test]
fn a_slow_network_needs_helpers() {
    let mut sim = Sim::new(10, Config::default(), Network { loss: 0.0, delay: (1, 300) }, 1, false);
    sim.run(100_000);
    // Two messages for each of the 10 members and 100 periods, and more for each ack that took over 300 ms.
    assert!(sim.messages > 2_500, "{}", sim.messages);
}

#[test]
fn a_slow_member_neither_reads_nor_gets_a_word_out() {
    let mut sim = Sim::new(4, Config::default(), Network::default(), 1, false);
    sim.slow_down(0, 9_000);
    sim.slow_down(0, 1);
    let new = sim.join(1);
    sim.run(8_999);
    assert_eq!(sim.nodes[0].state_of(new), None);
    assert!(sim.nodes[2].state_of(new).is_some() && sim.nodes[3].state_of(new).is_some());
    let blames = |sim: &Sim, at_others| {
        let said = |by, u: &swim_lite::node::Update| u.by == 0 && u.state == State::Suspect && (by != 0) == at_others;
        sim.log.iter().filter(|(_, by, e)| matches!(e, Event::Changed(u) if said(*by, u))).count()
    };
    assert_eq!((blames(&sim, false), blames(&sim, true)), (0, 0), "stuck in sending its first ping");
    sim.run(12_000);
    assert_eq!(sim.nodes[0].state_of(new), Some(State::Alive));
    assert_eq!(blames(&sim, false), 1, "the time for the answer is over");
    assert!(blames(&sim, true) > 0);
}

#[test]
fn a_slow_member_that_crashes_never_gets_its_words_out() {
    let mut sim = Sim::new(4, Config::default(), Network::default(), 1, false);
    sim.slow_down(0, 9_000);
    sim.run(5_000);
    let before = sim.messages;
    sim.crash(0);
    for id in 1..4 {
        sim.crash(id);
    }
    sim.run(20_000);
    assert_eq!(sim.messages, before);
}

#[test]
fn each_member_probes_each_other_at_most_2n_minus_1_periods_apart() {
    let (n, period) = (12, Config::default().period);
    let mut sim = Sim::new(n, Config::default(), Network::default(), 3, true);
    sim.run(500 * period);
    let mut last = BTreeMap::new();
    let mut longest = 0;
    for (at, by, event) in &sim.log {
        let Event::Probed { target, .. } = event else { continue };
        if let Some(before) = last.insert((by, target), at) {
            longest = longest.max((at - before) / period);
        }
    }
    assert_eq!(last.len(), 12 * 11);
    // The list holds the 11 others.
    assert!(longest < 2 * 11, "{longest}");
    assert!(longest > 11, "the order is shuffled after each round");
}

#[test]
fn a_new_member_needs_to_know_only_one() {
    let mut sim = Sim::new(30, Config::default(), Network::default(), 5, false);
    sim.crash(4);
    sim.run(60_000);
    let new = sim.join(9);
    sim.run(75_000);
    assert_eq!(sim.believers(new, State::Alive), 29);
    let node = &sim.nodes[new as usize];
    assert!((0..30).all(|id| node.state_of(id) == Some(if id == 4 { State::Faulty } else { State::Alive })));
}

#[test]
fn a_member_that_was_wrongly_declared_faulty_comes_back() {
    let mut sim = Sim::new(30, without_suspicion(), Network { loss: 0.2, delay: (1, 20) }, 1, false);
    sim.run(100_000);
    let events = |state| sim.log.iter().filter(|(_, _, e)| matches!(e, Event::Changed(u) if u.state == state)).count();
    assert!(events(State::Faulty) > 1000 && events(State::Alive) > 1000);
}

#[test]
fn as_the_paper_says_crashes_are_found_in_a_constant_time() {
    for n in [8, 64] {
        // The standard deviation of the average is 0.02.
        close(first_detection(n, 2000), first_detection_round_robin(n), 0.06);
    }
    close(first_detection_formula(100_000), 1.0 / (1.0 - (-1.0f64).exp()), 1e-4);
}

#[test]
fn as_the_paper_says_helpers_make_false_alarms_rare() {
    for (loss, helpers) in [(0.2, 0), (0.2, 1), (0.2, 3), (0.4, 3)] {
        // 30,000 probes, so 3.5 standard deviations are at most 0.01.
        close(failed_probes(60, loss, helpers, 500), failed_probes_formula(loss, helpers), 0.01);
    }
}

#[test]
fn as_the_paper_says_the_load_does_not_grow() {
    for n in [4, 100] {
        close(load(n), 2.0, 0.05);
    }
}

#[test]
fn news_spreads_at_least_as_fast_as_the_paper_says() {
    let known = spread(64, 6, 40);
    close(known[0], 1.0, 0.1);
    for (t, known) in known.iter().enumerate().skip(1) {
        assert!(*known >= spread_formula(64, t as f64) - 1.0, "period {t}: {known}");
    }
    close(known[6], 63.0, 0.1);
}

#[test]
fn suspicion_prevents_false_alarms_as_long_as_gossip_keeps_up() {
    let wide = Config { piggyback: 30, ..Config::default() };
    let [without, with, wide] = [(0.1, without_suspicion()), (0.1, Config::default()), (0.2, wide)]
        .map(|(loss, config)| wrongly_faulty(60, loss, config, 300));
    assert!(without > 50, "{without}");
    assert_eq!(with, 0);
    assert!(wide <= 2, "{wide}");
    assert!(wrongly_faulty(100, 0.2, Config::default(), 300) > 100);
}
