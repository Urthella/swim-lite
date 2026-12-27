//! One member. It has no clock, no socket and no thread: the caller passes the time and the messages in, and
//! sends what comes out.

use crate::rng::Rng;
use std::collections::BTreeMap;

pub type Id = u32;
/// Milliseconds.
pub type Time = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Alive,
    Suspect,
    Faulty,
}

/// What is known about a member, and what gossip carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Update {
    pub id: Id,
    pub state: State,
    pub incarnation: u32,
}

impl Update {
    /// The order of preference of section 4.2, with one change: there `Faulty` is final, and the member has to
    /// come back under another name. Here, as in memberlist, a higher incarnation brings it back.
    pub fn overrides(&self, old: &Update) -> bool {
        use State::*;
        match (self.state, old.state) {
            (Suspect, Alive) => self.incarnation >= old.incarnation,
            (Faulty, Alive | Suspect) => self.incarnation >= old.incarnation,
            _ => self.incarnation > old.incarnation,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Body {
    Ping {
        seq: u64,
    },
    Ack {
        seq: u64,
    },
    /// "Ping `target` for me."
    PingReq {
        seq: u64,
        target: Id,
    },
    /// A new member to one that it knows.
    Join,
    /// The answer to `Join`: the gossip holds everyone.
    Welcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub from: Id,
    pub body: Body,
    pub gossip: Vec<Update>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A protocol period ended. `answered` is whether an ack came, directly or through others.
    Probed { target: Id, answered: bool },
    /// The local list changed.
    Changed(Update),
}

#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// T' in the paper.
    pub period: Time,
    /// How long to wait for a direct ack before asking others.
    pub timeout: Time,
    /// How many others to ask: k in the paper.
    pub helpers: usize,
    /// An update is passed on `lambda * log2(n)` times.
    pub lambda: f64,
    /// Updates per message.
    pub piggyback: usize,
    /// How long a suspect may stay one: `alpha * log10(n)` periods. `None` turns suspicion off, as in section 3.
    pub suspicion: Option<f64>,
}

impl Default for Config {
    fn default() -> Self {
        Config { period: 1000, timeout: 300, helpers: 3, lambda: 3.0, piggyback: 6, suspicion: Some(5.0) }
    }
}

struct Probe {
    target: Id,
    seq: u64,
    asked_others: bool,
    answered: bool,
    started: Time,
}

struct Rumor {
    update: Update,
    sent: u32,
}

pub struct Node {
    pub id: Id,
    config: Config,
    rng: Rng,
    incarnation: u32,
    /// Everyone but itself, the faulty ones too.
    members: BTreeMap<Id, Update>,
    /// When a suspect becomes faulty.
    suspects: BTreeMap<Id, Time>,
    /// Probe targets in random order. `next` goes round it once, then it is shuffled again (section 4.3).
    order: Vec<Id>,
    next: usize,
    probe: Option<Probe>,
    next_period: Time,
    /// Pings sent for others: own seq -> (who asked, their seq, when to forget it).
    relays: BTreeMap<u64, (Id, u64, Time)>,
    rumors: Vec<Rumor>,
    seq: u64,
    pub events: Vec<Event>,
}

pub type Out = Vec<(Id, Message)>;

impl Node {
    /// A member that knows `peers` already. Its first protocol period starts at `start`.
    pub fn new(id: Id, peers: impl Iterator<Item = Id>, config: Config, mut rng: Rng, start: Time) -> Self {
        let members: BTreeMap<_, _> =
            peers.filter(|&p| p != id).map(|id| (id, Update { id, state: State::Alive, incarnation: 0 })).collect();
        let mut order: Vec<Id> = members.keys().copied().collect();
        rng.shuffle(&mut order);
        Node {
            id,
            config,
            rng,
            incarnation: 0,
            members,
            suspects: BTreeMap::new(),
            order,
            next: 0,
            probe: None,
            next_period: start,
            relays: BTreeMap::new(),
            rumors: Vec::new(),
            seq: 0,
            events: Vec::new(),
        }
    }

    /// Ask `contact` to let this member in.
    pub fn join(&mut self, contact: Id, out: &mut Out) {
        self.spread(Update { id: self.id, state: State::Alive, incarnation: self.incarnation });
        self.send(contact, Body::Join, out);
    }

    pub fn state_of(&self, id: Id) -> Option<State> {
        self.members.get(&id).map(|m| m.state)
    }

    /// When `tick` has something to do.
    pub fn wake(&self) -> Time {
        let help =
            self.probe.as_ref().filter(|p| !p.answered && !p.asked_others).map(|p| p.started + self.config.timeout);
        let suspect = self.suspects.values().min().copied();
        [help, suspect].into_iter().flatten().fold(self.next_period, Time::min)
    }

    pub fn tick(&mut self, now: Time, out: &mut Out) {
        let expired: Vec<Id> = self.suspects.iter().filter(|&(_, &at)| at <= now).map(|(&id, _)| id).collect();
        for id in expired {
            let incarnation = self.members[&id].incarnation;
            self.learn(Update { id, state: State::Faulty, incarnation }, now);
        }
        if now >= self.next_period {
            self.end_period(now);
            self.next_period = now + self.config.period;
            self.start_period(now, out);
        } else if let Some(p) = &mut self.probe
            && !p.answered
            && !p.asked_others
            && now >= p.started + self.config.timeout
        {
            p.asked_others = true;
            let (target, seq) = (p.target, p.seq);
            for helper in self.pick_helpers(target) {
                self.send(helper, Body::PingReq { seq, target }, out);
            }
        }
    }

    fn end_period(&mut self, now: Time) {
        self.relays.retain(|_, &mut (_, _, until)| until > now);
        let Some(Probe { target, answered, .. }) = self.probe.take() else {
            return;
        };
        self.events.push(Event::Probed { target, answered });
        if !answered {
            let incarnation = self.members[&target].incarnation;
            let state = if self.config.suspicion.is_some() { State::Suspect } else { State::Faulty };
            self.learn(Update { id: target, state, incarnation }, now);
        }
    }

    fn start_period(&mut self, now: Time, out: &mut Out) {
        for _ in 0..=self.order.len() {
            if self.next >= self.order.len() {
                self.next = 0;
                self.rng.shuffle(&mut self.order);
            }
            let Some(&target) = self.order.get(self.next) else {
                return;
            };
            self.next += 1;
            if self.members[&target].state != State::Faulty {
                let seq = self.next_seq();
                self.probe = Some(Probe { target, seq, asked_others: false, answered: false, started: now });
                self.send(target, Body::Ping { seq }, out);
                return;
            }
        }
    }

    fn pick_helpers(&mut self, target: Id) -> Vec<Id> {
        let mut others: Vec<Id> =
            self.members.values().filter(|m| m.state != State::Faulty && m.id != target).map(|m| m.id).collect();
        self.rng.shuffle(&mut others);
        others.truncate(self.config.helpers);
        others
    }

    pub fn receive(&mut self, now: Time, message: Message, out: &mut Out) {
        let Message { from, body, gossip } = message;
        for update in gossip {
            self.learn(update, now);
        }
        match body {
            Body::Ping { seq } => self.send(from, Body::Ack { seq }, out),
            Body::PingReq { seq, target } => {
                let own = self.next_seq();
                self.relays.insert(own, (from, seq, now + self.config.period));
                self.send(target, Body::Ping { seq: own }, out);
            }
            Body::Ack { seq } => {
                if let Some((asker, their_seq, _)) = self.relays.remove(&seq) {
                    self.send(asker, Body::Ack { seq: their_seq }, out);
                } else if let Some(p) = &mut self.probe
                    && p.seq == seq
                {
                    p.answered = true;
                }
            }
            Body::Join => {
                let me = Update { id: self.id, state: State::Alive, incarnation: self.incarnation };
                let gossip = self.members.values().copied().chain([me]).collect();
                out.push((from, Message { from: self.id, body: Body::Welcome, gossip }));
            }
            Body::Welcome => {}
        }
    }

    /// Takes in what it found out or was told, and passes it on if it is news.
    fn learn(&mut self, update: Update, now: Time) {
        if update.id == self.id {
            if update.state != State::Alive && update.incarnation >= self.incarnation {
                self.incarnation = update.incarnation + 1;
                self.spread(Update { id: self.id, state: State::Alive, incarnation: self.incarnation });
            }
            return;
        }
        match self.members.get(&update.id) {
            Some(old) if !update.overrides(old) => return,
            Some(_) => {}
            None => {
                let at = self.rng.below(self.order.len() as u64 + 1) as usize;
                self.order.insert(at, update.id);
                if at < self.next {
                    self.next += 1;
                }
            }
        }
        self.members.insert(update.id, update);
        self.suspects.remove(&update.id);
        if update.state == State::Suspect {
            self.suspects.insert(update.id, now + self.suspicion_timeout());
        }
        self.events.push(Event::Changed(update));
        self.spread(update);
    }

    fn size(&self) -> f64 {
        1.0 + self.members.values().filter(|m| m.state != State::Faulty).count() as f64
    }

    fn suspicion_timeout(&self) -> Time {
        let alpha = self.config.suspicion.unwrap_or(0.0);
        (alpha * self.size().log10().max(1.0) * self.config.period as f64) as Time
    }

    fn spread(&mut self, update: Update) {
        self.rumors.retain(|r| r.update.id != update.id);
        self.rumors.push(Rumor { update, sent: 0 });
    }

    /// Those that went out least go first, and each goes out a limited number of times.
    fn send(&mut self, to: Id, body: Body, out: &mut Out) {
        self.rumors.sort_by_key(|r| r.sent);
        let gossip = self.rumors.iter_mut().take(self.config.piggyback).map(|r| {
            r.sent += 1;
            r.update
        });
        out.push((to, Message { from: self.id, body, gossip: gossip.collect() }));
        let limit = (self.config.lambda * self.size().log2()).ceil() as u32;
        self.rumors.retain(|r| r.sent < limit);
    }

    fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }
}
