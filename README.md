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

## How it is built

- `src/node.rs`: one member. It has no clock, socket or thread. Time and messages go in, messages come out.
- `src/sim.rs`: the network. It loses and delays messages and crashes members, all from one seed.
- `src/measure.rs`: the experiments and the formulas.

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
