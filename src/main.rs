use swim_lite::measure::*;
use swim_lite::node::Config;

fn main() {
    println!("Periods until someone finds a crashed member (5000 crashes)");
    println!("  members  measured  round robin  the paper's formula, for random targets");
    for (n, m) in rows(&[8, 32, 128], |n| first_detection(n, 5000)) {
        println!("  {n:>7}  {m:>8.3}  {:>11.3}  {:>7.3}", first_detection_round_robin(n), first_detection_formula(n));
    }
    println!("\nProbes of a healthy member that fail (100 members, 1000 periods)");
    println!("  lost messages  helpers  measured  formula");
    let cases = [(0.05, 1), (0.05, 3), (0.2, 0), (0.2, 1), (0.2, 3), (0.4, 3)];
    for ((loss, helpers), m) in rows(&cases, |(loss, helpers)| failed_probes(100, loss, helpers, 1000)) {
        let f = failed_probes_formula(loss, helpers);
        println!("  {:>12}%  {helpers:>7}  {:>7.3}%  {:>6.3}%", loss * 100.0, m * 100.0, f * 100.0);
    }
    println!("\nMembers that know of a crash, of the 127 that are up (200 crashes)");
    println!("  periods  measured  formula");
    for (t, known) in spread(128, 6, 200).iter().enumerate() {
        println!("  {t:>7}  {known:>8.1}  {:>7.1}", spread_formula(128, t as f64));
    }
    println!("\nMessages that a member sends in a period");
    println!("  members  measured");
    for (n, m) in rows(&[8, 32, 128], load) {
        println!("  {n:>7}  {m:>8.2}");
    }
    println!("\nHealthy members declared faulty (100 members, 1000 periods)");
    println!("  lost messages  no suspicion  suspicion  suspicion, 30 updates a message");
    let wide = Config { piggyback: 30, ..Config::default() };
    let all = |loss| [without_suspicion(), Config::default(), wide].map(|c| wrongly_faulty(100, loss, c, 1000));
    for (loss, [without, with, wide]) in rows(&[0.05, 0.1, 0.15, 0.2], all) {
        println!("  {:>12}%  {without:>12}  {with:>9}  {wide:>9}", loss * 100.0);
    }
}
