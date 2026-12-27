use swim_lite::measure::*;
use swim_lite::node::{Config, Lifeguard};

const NONE: Lifeguard = Lifeguard::NONE;

fn main() {
    let ways = [
        ("SWIM", NONE),
        ("+ probe", Lifeguard { probe: true, ..NONE }),
        ("+ suspicion", Lifeguard { suspicion: true, ..NONE }),
        ("+ buddy", Lifeguard { buddy: true, ..NONE }),
        ("all three", Lifeguard::ALL),
    ];
    for piggyback in [6, 30] {
        println!("Healthy members taken for faulty while others are slow, {piggyback} updates a message");
        println!(
            "(128 members; 4, 16 or 32 are stuck for 2, 8, 16 or 33 s at a time, with 1 ms to 16 s in between; 96 runs)"
        );
        println!("  protocol     anywhere          at healthy members");
        let table = rows(&ways, |(_, lifeguard)| {
            let config = Config { lifeguard, piggyback, ..Config::default() };
            let mut sum = Harm::default();
            for slow in [4, 16, 32] {
                for pause in [2_048, 8_192, 16_384, 32_768] {
                    for rest in [1, 4, 16, 64, 256, 1_024, 4_096, 16_384] {
                        let h = slow_members(config, slow, pause, rest, 1);
                        sum.anywhere += h.anywhere;
                        sum.at_healthy += h.at_healthy;
                    }
                }
            }
            sum
        });
        let swim = &table[0].1;
        let share = |a: usize, b: usize| 100.0 * a as f64 / b as f64;
        for ((name, _), h) in &table {
            let (a, b) = (share(h.anywhere, swim.anywhere), share(h.at_healthy, swim.at_healthy));
            println!("  {name:<11}  {:>8} {a:>6.2}%  {:>10} {b:>6.2}%", h.anywhere, h.at_healthy);
        }
        println!();
    }
    println!("Seconds from a crash until members know (100 crashes, median and worst)");
    println!("  protocol     the first       all");
    for ((name, _), (mut first, mut all)) in rows(&[ways[0], ways[4]], |(_, way)| crash_times(way, 100)) {
        first.sort();
        all.sort();
        let s = |v: &[u64], i: usize| v[i] as f64 / 1000.0;
        println!(
            "  {name:<11}  {:>4.1} {:>5.1}  {:>6.1} {:>5.1}",
            s(&first, 50),
            s(&first, 99),
            s(&all, 50),
            s(&all, 99)
        );
    }
}
