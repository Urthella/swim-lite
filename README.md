# swim-lite

The SWIM group membership protocol in Rust, on a simulated network, measured against the formulas of its paper.

[SWIM](https://www.cs.cornell.edu/projects/Quicksilver/public_pdfs/SWIM.pdf) (Das, Gupta, Motivala, 2002) is how
the members of a cluster find out who is up. Consul, Nomad and Serf use a descendant of it. Each member pings one
other in every period, asks a few helpers if no answer comes, and passes on what it knows inside those same messages.
So nobody has to talk to everybody.

The paper says how fast that finds a crash and how often it is wrong. This repository implements the protocol from
scratch, without dependencies, and checks those claims.

## What came out

`cargo run --release` prints these tables. One seed decides everything, so your run gives the same numbers.

A crash is found after the same short time, however large the group is. The paper's formula is for targets picked at
random. Going round a shuffled list, as section 4.3 proposes, is a little faster in a small group:

```text
Periods until someone finds a crashed member (5000 crashes)
  members  measured  round robin  the paper's formula, for random targets
        8     1.465        1.457    1.515
       32     1.538        1.551    1.567
      128     1.585        1.574    1.578
```

Asking helpers makes a wrong "no answer" rare when the network loses messages:

```text
Probes of a healthy member that fail (100 members, 1000 periods)
  lost messages  helpers  measured  formula
             5%        1    1.748%   1.809%
             5%        3    0.056%   0.062%
            20%        0   35.846%  36.000%
            20%        1   21.029%  21.254%
            20%        3    7.267%   7.409%
            40%        3   42.184%  42.202%
```

News spreads like an epidemic. It is ahead of the formula, which counts one source: here others find the same crash
themselves in the meantime.

```text
Members that know of a crash, of the 127 that are up (200 crashes)
  periods  measured  formula
        0       1.0      1.0
        1      11.1      7.0
        2      48.0     38.0
        3     104.7     96.2
        4     125.8    121.7
        5     127.0    126.2
        6     127.0    126.9
```

A member sends 2.00 messages in a period, in a group of 8 as in one of 128.

The surprise was suspicion. A member that does not answer is first only suspected, and has some seconds to object.
That removes the false alarms, until the network loses so much that there is more news than fits into the messages.
Then the objections come too late, and suspicion is no better than none. More room in each message brings it back:

```text
Healthy members declared faulty (100 members, 1000 periods)
  lost messages  no suspicion  suspicion  suspicion, 30 updates a message
             5%            56          0          0
            10%           741          0          0
            15%          2587       1486          0
            20%          4226       4412          1
```

## Lifeguard

SWIM has a blind spot: a member that is slow itself takes the others for dead, since it does not get to their answers
in time. [Lifeguard](https://arxiv.org/abs/1707.00788) (Dadgar, Phillips, Currey, 2017), which HashiCorp added to
memberlist, adds three things. Each has a switch here:

- `probe`: a member whose probes go wrong doubts itself first. It probes more slowly and waits longer. Helpers say so
  when they get no answer either, so it can tell a dead target from its own trouble.
- `suspicion`: a suspicion starts six times as long, and shortens as others come to share it.
- `buddy`: a ping to a suspect carries the suspicion, so that it can object at once.

`cargo run --release --example lifeguard` makes some members slow the way the paper does: at the first message that they
want to send, they get stuck, and they read nothing either. I assume that the time for answers and suspicions goes on
meanwhile. The cases are part of the paper's interval experiment, with one run each instead of ten.

```text
Healthy members taken for faulty while others are slow, 6 updates a message
(128 members; 4, 16 or 32 are stuck for 2, 8, 16 or 33 s at a time, with 1 ms to 16 s in between; 96 runs)
  protocol     anywhere          at healthy members
  SWIM           291920 100.00%      229171 100.00%
  + probe        196526  67.32%      149186  65.10%
  + suspicion     58527  20.05%       46498  20.29%
  + buddy        187538  64.24%      146640  63.99%
  all three       15239   5.22%       12128   5.29%

Healthy members taken for faulty while others are slow, 30 updates a message
(128 members; 4, 16 or 32 are stuck for 2, 8, 16 or 33 s at a time, with 1 ms to 16 s in between; 96 runs)
  protocol     anywhere          at healthy members
  SWIM            24296 100.00%        1051 100.00%
  + probe         26824 110.41%        1123 106.85%
  + suspicion       144   0.59%          10   0.95%
  + buddy         23210  95.53%         373  35.49%
  all three         201   0.83%          13   1.24%
```

Real crashes are found just as fast, since many members notice them and agree:

```text
Seconds from a crash until members know (100 crashes, median and worst)
  protocol     the first       all
  SWIM         12.5  16.8    15.3  19.9
  all three    12.5  16.8    15.4  19.9
```

The paper has, in the same order: `probe` 67.72% and 32.88%, `suspicion` 3.00% and 6.71%, `buddy` 94.08% and 44.57%, all
three 1.53% and 1.89%. With 30 updates a message this simulation agrees that `suspicion` does most of the work and
`buddy` helps mostly at the healthy members. It does not agree on `probe`, which alone makes things worse here. A likely
reason, not tested: news travels only in probes here, so a member that probes less also hears and tells less, while
memberlist gossips apart from its probes. That would also fit how much more harm there is with 6 updates a message.
memberlist also probes over TCP and exchanges its full state now and then, and waits 500 ms for an answer, not 300.

## How it is built

- `src/node.rs`: one member. It has no clock, socket or thread. Time and messages go in, messages come out.
- `src/sim.rs`: the network. It loses and delays messages and crashes members, all from one seed.
- `src/measure.rs`: the experiments and the formulas.
- `tests/node.rs` and `tests/lifeguard.rs` drive one member by hand, `tests/group.rs` whole groups.

```rust
use swim_lite::{node::{Config, State}, sim::{Network, Sim}};

let mut sim = Sim::new(50, Config::default(), Network { loss: 0.1, delay: (1, 20) }, 1, false);
sim.crash(7);
sim.run(60_000);
assert_eq!(sim.believers(7, State::Faulty), 49);
```

## Where it differs from the paper

- A member that was declared faulty comes back when it objects, as in
  [memberlist](https://github.com/hashicorp/memberlist). In the paper nothing overrides "faulty".
- Only the suspect itself can object. In the paper, a member that gets an answer from a suspect can also clear it.
- Members that were declared faulty stay in the list for good, so a group that changes a lot grows.

## Limits

This is for learning and measuring, not for a cluster. There is no real network, no encryption, and no exchange of
full state after a split: two halves that declared each other faulty do not find back together. A new member asks only
once to be let in, so if that message or the answer is lost, it stays out.

## License

MIT
