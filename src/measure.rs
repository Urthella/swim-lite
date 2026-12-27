//! The experiments. Each gives a number that the SWIM paper has a formula for, or compares two ways.

use crate::node::{Config, Event, Lifeguard, State, Time};
use crate::sim::{Network, Sim};
use std::collections::BTreeSet;

/// Runs the rows of a table at the same time, and keeps their order.
pub fn rows<T: Copy + Send + Sync, R: Send>(rows: &[T], run: impl Fn(T) -> R + Sync) -> Vec<(T, R)> {
    std::thread::scope(|s| {
        let run = &run;
        let threads: Vec<_> = rows.iter().map(|&row| s.spawn(move || run(row))).collect();
        rows.iter().copied().zip(threads.into_iter().map(|t| t.join().unwrap())).collect()
    })
}

pub fn without_suspicion() -> Config {
    Config { suspicion: None, ..Config::default() }
}

/// Section 3.1: the periods until some member declares a crashed one faulty, on average.
pub fn first_detection(n: u32, runs: u64) -> f64 {
    let config = without_suspicion();
    let total: u64 = (0..runs)
        .map(|seed| {
            let mut sim = Sim::new(n, config, Network::default(), seed, true);
            sim.crash(0);
            let mut end = 0;
            while sim.faulty().next().is_none() {
                end += config.period;
                sim.run(end);
            }
            end / config.period
        })
        .sum();
    total as f64 / runs as f64
}

/// 1 / (1 - e^-q) with q = 1, for a group of `n` instead of a very large one.
pub fn first_detection_formula(n: u32) -> f64 {
    let others = f64::from(n - 1);
    1.0 / (1.0 - (1.0 - 1.0 / others).powf(others))
}

/// The same when each member goes round its list (section 4.3) instead of picking at random each time.
pub fn first_detection_round_robin(n: u32) -> f64 {
    let others = f64::from(n - 1);
    (0..n - 1).map(|t| (1.0 - f64::from(t) / others).powf(others)).sum()
}

/// Section 3.1: the share of probes of healthy members that nobody could get an answer to.
pub fn failed_probes(n: u32, loss: f64, helpers: usize, periods: u64) -> f64 {
    let config = Config { helpers, ..Config::default() };
    let mut sim = Sim::new(n, config, Network { loss, ..Network::default() }, 1, false);
    sim.run(periods * config.period);
    let answers: Vec<bool> = sim
        .log
        .iter()
        .filter_map(|(_, _, e)| if let Event::Probed { answered, .. } = e { Some(*answered) } else { None })
        .collect();
    answers.iter().filter(|&&a| !a).count() as f64 / answers.len() as f64
}

/// The direct way takes 2 messages, and the way through each helper 4.
pub fn failed_probes_formula(loss: f64, helpers: usize) -> f64 {
    let q = 1.0 - loss;
    (1.0 - q.powi(2)) * (1.0 - q.powi(4)).powi(helpers as i32)
}

/// Section 4.1: how many members know of a crash, 0, 1, 2... periods after the first one found out. The average.
pub fn spread(n: u32, periods: usize, runs: u64) -> Vec<f64> {
    let config = without_suspicion();
    let mut known = vec![0.0; periods + 1];
    for seed in 0..runs {
        let mut sim = Sim::new(n, config, Network::default(), seed, false);
        sim.crash(0);
        while sim.believers(0, State::Faulty) == 0 {
            sim.run(sim.now + 1);
        }
        let start = sim.now;
        for (t, k) in known.iter_mut().enumerate() {
            sim.run(start + t as Time * config.period);
            *k += sim.believers(0, State::Faulty) as f64;
        }
    }
    known.iter().map(|k| k / runs as f64).collect()
}

/// The epidemic equation of the paper, for the `n - 1` that are up.
pub fn spread_formula(n: u32, t: f64) -> f64 {
    let n = f64::from(n - 1);
    n / (1.0 + (n - 1.0) * (-(2.0 - 1.0 / n) * t).exp())
}

/// Messages that a member sends in a period.
pub fn load(n: u32) -> f64 {
    let mut sim = Sim::new(n, Config::default(), Network::default(), 1, false);
    sim.run(100_000);
    sim.messages as f64 / f64::from(n) / 100.0
}

/// How often the group declared a healthy member faulty. All who hear of it count as one.
pub fn wrongly_faulty(n: u32, loss: f64, config: Config, periods: u64) -> usize {
    let mut sim = Sim::new(n, config, Network { loss, ..Network::default() }, 1, false);
    sim.run(periods * config.period);
    sim.faulty().map(|(_, _, u)| (u.id, u.incarnation)).collect::<BTreeSet<_>>().len()
}

/// What went wrong in a group with slow members.
#[derive(Debug, Default, PartialEq)]
pub struct Harm {
    /// A member, slow or not, that took a healthy one for faulty. FP in the Lifeguard paper.
    pub anywhere: usize,
    /// Only those where neither of the two was slow: FP-.
    pub at_healthy: usize,
}

/// One case of the interval experiment of the Lifeguard paper: `slow` of 128 members send and read nothing for `pause`
/// ms, then are fine for `rest` ms, again and again for two minutes.
pub fn slow_members(config: Config, slow: u32, pause: Time, rest: Time, seed: u64) -> Harm {
    let mut sim = Sim::new(128, config, Network::default(), seed, false);
    sim.run(15_000);
    while sim.now < 135_000 {
        (0..slow).for_each(|id| sim.slow_down(id, pause));
        sim.run(sim.now + pause + rest);
    }
    let mut harm = Harm::default();
    for (_, by, _) in sim.faulty().filter(|(_, _, u)| u.id >= slow) {
        harm.anywhere += 1;
        harm.at_healthy += usize::from(by >= slow);
    }
    harm
}

/// Milliseconds from a crash until the first member calls it one, and until all do, for each of `runs` crashes.
pub fn crash_times(lifeguard: Lifeguard, runs: u64) -> (Vec<Time>, Vec<Time>) {
    let config = Config { lifeguard, ..Config::default() };
    let times = |seed| {
        let mut sim = Sim::new(128, config, Network::default(), seed, false);
        sim.run(5_000);
        sim.crash(0);
        while sim.believers(0, State::Faulty) < 127 {
            sim.run(sim.now + 1_000);
        }
        let mut faulty = sim.faulty().map(|(at, ..)| at);
        let first = faulty.next().unwrap();
        (first - 5_000, faulty.next_back().unwrap() - 5_000)
    };
    (0..runs).map(times).unzip()
}
