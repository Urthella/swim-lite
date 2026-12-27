//! A network that loses and delays messages, and members that crash. Everything follows from one seed.

use crate::node::{Config, Event, Id, Message, Node, Out, State, Time, Update};
use crate::rng::Rng;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug)]
pub struct Network {
    /// The chance that a message is lost, each on its own.
    pub loss: f64,
    /// Each message takes between these many milliseconds.
    pub delay: (Time, Time),
}

impl Default for Network {
    fn default() -> Self {
        Network { loss: 0.0, delay: (1, 20) }
    }
}

enum What {
    /// From a member that was stuck.
    Send(Id, Id, Message),
    Deliver(Id, Message),
    Wake(Id),
}

pub struct Sim {
    pub now: Time,
    pub nodes: Vec<Node>,
    crashed: Vec<bool>,
    /// Until when a member neither gets a message out nor looks at one.
    slow_until: Vec<Time>,
    network: Network,
    config: Config,
    rng: Rng,
    /// By time, then by the order in which they were made.
    queue: BTreeMap<(Time, u64), What>,
    made: u64,
    /// What happened, at which member.
    pub log: Vec<(Time, Id, Event)>,
    pub messages: u64,
}

impl Sim {
    /// `n` members that know each other. They all start a period at time 0 if `in_step`, and at random times if not.
    pub fn new(n: u32, config: Config, network: Network, seed: u64, in_step: bool) -> Self {
        let mut rng = Rng(seed);
        let mut sim = Sim {
            now: 0,
            nodes: Vec::new(),
            crashed: vec![false; n as usize],
            slow_until: vec![0; n as usize],
            network,
            config,
            rng: Rng(0),
            queue: BTreeMap::new(),
            made: 0,
            log: Vec::new(),
            messages: 0,
        };
        for id in 0..n {
            let start = if in_step { 0 } else { rng.below(config.period) };
            sim.nodes.push(Node::new(id, 0..n, config, Rng(rng.draw()), start));
            sim.push(start, What::Wake(id));
        }
        sim.rng = rng;
        sim
    }

    fn push(&mut self, at: Time, what: What) {
        self.made += 1;
        self.queue.insert((at, self.made), what);
    }

    pub fn crash(&mut self, id: Id) {
        self.crashed[id as usize] = true;
    }

    /// For the next `time` milliseconds `id` gets no message out and looks at none. As in the Lifeguard paper, it is
    /// stuck in what it does at that point: its probing waits for the message to get out. The time for its answers and
    /// its suspicions goes on.
    pub fn slow_down(&mut self, id: Id, time: Time) {
        let until = &mut self.slow_until[id as usize];
        *until = (*until).max(self.now + time);
    }

    /// Adds a member that knows only `contact`.
    pub fn join(&mut self, contact: Id) -> Id {
        let id = self.nodes.len() as Id;
        let mut node = Node::new(id, std::iter::empty(), self.config, Rng(self.rng.draw()), self.now + 1);
        let mut out = Out::new();
        node.join(contact, &mut out);
        self.nodes.push(node);
        self.crashed.push(false);
        self.slow_until.push(0);
        self.after(id, out);
        id
    }

    /// Runs up to and including the time `until`.
    pub fn run(&mut self, until: Time) {
        while let Some((&(at, order), _)) = self.queue.first_key_value()
            && at <= until
        {
            let what = self.queue.remove(&(at, order)).unwrap();
            self.now = at;
            let mut out = Out::new();
            let id = match what {
                What::Send(id, ..) | What::Deliver(id, _) | What::Wake(id) if self.crashed[id as usize] => continue,
                // Woken for something that has been settled since then.
                What::Wake(id) if self.nodes[id as usize].wake() > at => continue,
                What::Wake(id) => {
                    self.nodes[id as usize].tick(at, &mut out);
                    if !out.is_empty() {
                        self.nodes[id as usize].hold(self.slow_until[id as usize]);
                    }
                    id
                }
                What::Send(id, to, message) => {
                    self.send(id, to, message);
                    continue;
                }
                What::Deliver(id, message) if self.slow_until[id as usize] > at => {
                    self.push(self.slow_until[id as usize], What::Deliver(id, message));
                    continue;
                }
                What::Deliver(id, message) => {
                    self.nodes[id as usize].receive(at, message, &mut out);
                    id
                }
            };
            self.after(id, out);
        }
        self.now = until;
    }

    fn send(&mut self, id: Id, to: Id, message: Message) {
        let free = self.slow_until[id as usize];
        if free > self.now {
            return self.push(free, What::Send(id, to, message));
        }
        self.messages += 1;
        if !self.rng.chance(self.network.loss) {
            let (least, most) = self.network.delay;
            let delay = least + self.rng.below(most - least + 1);
            self.push(self.now + delay, What::Deliver(to, message));
        }
    }

    fn after(&mut self, id: Id, out: Out) {
        for (to, message) in out {
            self.send(id, to, message);
        }
        let node = &mut self.nodes[id as usize];
        self.log.extend(node.events.drain(..).map(|e| (self.now, id, e)));
        let wake = node.wake().max(self.now);
        self.push(wake, What::Wake(id));
    }

    /// Each time that a member took another one for faulty: when, who, and what it noted.
    pub fn faulty(&self) -> impl DoubleEndedIterator<Item = (Time, Id, Update)> + '_ {
        self.log.iter().filter_map(|&(at, by, event)| match event {
            Event::Changed(u) if u.state == State::Faulty => Some((at, by, u)),
            _ => None,
        })
    }

    /// The members that are up and have `id` in the state `state`.
    pub fn believers(&self, id: Id, state: State) -> usize {
        self.up().filter(|&m| self.nodes[m as usize].state_of(id) == Some(state)).count()
    }

    pub fn up(&self) -> impl Iterator<Item = Id> + '_ {
        (0..self.nodes.len() as Id).filter(|&id| !self.crashed[id as usize])
    }
}
