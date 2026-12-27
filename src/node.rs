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
    /// Who says so. Only matters for suspicions: two that come from different members count as two.
    pub by: Id,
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
    /// From a helper: "I am here, but the target has not answered me either."
    Nack {
        seq: u64,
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

/// The three parts of Lifeguard (Dadgar, Phillips, Currey, 2017), each on its own switch. They make a member that is
/// slow itself doubt itself before it doubts the others.
#[derive(Clone, Copy, Debug, Default)]
pub struct Lifeguard {
    /// Probe more slowly and wait longer while its own probes go wrong.
    pub probe: bool,
    /// Start with a long suspicion, and shorten it for each other member that has the same one.
    pub suspicion: bool,
    /// Tell a suspect about it in every ping.
    pub buddy: bool,
}

impl Lifeguard {
    pub const NONE: Lifeguard = Lifeguard { probe: false, suspicion: false, buddy: false };
    pub const ALL: Lifeguard = Lifeguard { probe: true, suspicion: true, buddy: true };
}

/// S in the Lifeguard paper: how far a member's doubt in itself goes.
const WORST_HEALTH: u32 = 8;
/// K: so many others have to agree for the shortest suspicion.
const CONFIRMATIONS: usize = 3;
/// Beta: the longest suspicion is so many times the shortest.
const LONGEST: f64 = 6.0;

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
    pub lifeguard: Lifeguard,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            period: 1000,
            timeout: 300,
            helpers: 3,
            lambda: 3.0,
            piggyback: 6,
            suspicion: Some(5.0),
            lifeguard: Lifeguard::default(),
        }
    }
}

struct Probe {
    target: Id,
    seq: u64,
    asked_others: bool,
    answered: bool,
    /// When to ask others.
    ask_at: Time,
    /// Helpers that were asked and have not said a word.
    silent: Vec<Id>,
}

struct Suspicion {
    since: Time,
    /// Who suspects it, the first one included.
    by: Vec<Id>,
    /// When it becomes faulty.
    until: Time,
}

/// A ping sent for another member.
struct Relay {
    asker: Id,
    their_seq: u64,
    nack_at: Option<Time>,
    forget_at: Time,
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
    suspects: BTreeMap<Id, Suspicion>,
    /// 0 is good. LHM in the Lifeguard paper.
    health: u32,
    /// Probe targets in random order. `next` goes round it once, then it is shuffled again (section 4.3).
    order: Vec<Id>,
    next: usize,
    probe: Option<Probe>,
    next_period: Time,
    /// By the seq of the ping.
    relays: BTreeMap<u64, Relay>,
    rumors: Vec<Rumor>,
    seq: u64,
    pub events: Vec<Event>,
}

pub type Out = Vec<(Id, Message)>;

impl Node {
    /// A member that knows `peers` already. Its first protocol period starts at `start`.
    pub fn new(id: Id, peers: impl Iterator<Item = Id>, config: Config, mut rng: Rng, start: Time) -> Self {
        let members: BTreeMap<_, _> = peers
            .filter(|&p| p != id)
            .map(|id| (id, Update { by: id, id, state: State::Alive, incarnation: 0 }))
            .collect();
        let mut order: Vec<Id> = members.keys().copied().collect();
        rng.shuffle(&mut order);
        Node {
            id,
            config,
            rng,
            incarnation: 0,
            members,
            suspects: BTreeMap::new(),
            health: 0,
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
        self.spread(self.myself());
        self.send(contact, Body::Join, out);
    }

    fn myself(&self) -> Update {
        Update { by: self.id, id: self.id, state: State::Alive, incarnation: self.incarnation }
    }

    pub fn state_of(&self, id: Id) -> Option<State> {
        self.members.get(&id).map(|m| m.state)
    }

    /// When `tick` has something to do.
    pub fn wake(&self) -> Time {
        let help = self.probe.iter().filter(|p| !p.answered && !p.asked_others).map(|p| p.ask_at);
        let suspects = self.suspects.values().map(|s| s.until);
        let nacks = self.relays.values().filter_map(|r| r.nack_at);
        help.chain(suspects).chain(nacks).fold(self.next_period, Time::min)
    }

    pub fn tick(&mut self, now: Time, out: &mut Out) {
        let expired: Vec<Id> = self.suspects.iter().filter(|(_, s)| s.until <= now).map(|(&id, _)| id).collect();
        for id in expired {
            let incarnation = self.members[&id].incarnation;
            self.learn(Update { by: self.id, id, state: State::Faulty, incarnation }, now);
        }
        let mut nacks = Vec::new();
        for r in self.relays.values_mut().filter(|r| r.nack_at.is_some_and(|at| at <= now)) {
            r.nack_at = None;
            nacks.push((r.asker, r.their_seq));
        }
        for (asker, seq) in nacks {
            self.send(asker, Body::Nack { seq }, out);
        }
        if now >= self.next_period {
            self.end_period(now);
            self.next_period = now + self.config.period * self.patience();
            self.start_period(now, out);
        } else if let Some(p) = self.probe.as_ref().filter(|p| !p.answered && !p.asked_others && now >= p.ask_at) {
            let (target, seq) = (p.target, p.seq);
            let helpers = self.pick_helpers(target);
            for &helper in &helpers {
                self.send(helper, Body::PingReq { seq, target }, out);
            }
            let p = self.probe.as_mut().unwrap();
            p.asked_others = true;
            p.silent = helpers;
        }
    }

    /// Its probing goes on at `until` and not before. For a member that is stuck in sending a message.
    pub fn hold(&mut self, until: Time) {
        self.next_period = self.next_period.max(until);
    }

    /// How many times longer it takes its time because of its own health.
    fn patience(&self) -> Time {
        Time::from(if self.config.lifeguard.probe { self.health + 1 } else { 1 })
    }

    fn worse(&mut self) {
        self.health = (self.health + 1).min(WORST_HEALTH);
    }

    fn end_period(&mut self, now: Time) {
        self.relays.retain(|_, r| r.forget_at > now);
        let Some(Probe { target, answered, silent, .. }) = self.probe.take() else { return };
        self.events.push(Event::Probed { target, answered });
        if answered {
            self.health = self.health.saturating_sub(1);
        } else {
            self.worse();
            if !silent.is_empty() {
                self.worse();
            }
            let incarnation = self.members[&target].incarnation;
            let state = if self.config.suspicion.is_some() { State::Suspect } else { State::Faulty };
            self.learn(Update { by: self.id, id: target, state, incarnation }, now);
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
                let ask_at = now + self.config.timeout * self.patience();
                self.probe = Some(Probe { target, seq, asked_others: false, answered: false, ask_at, silent: vec![] });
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
                let nack_at = self.config.lifeguard.probe.then_some(now + self.config.timeout * 4 / 5);
                // The asker may be a patient one.
                let forget_at = now + self.config.period * Time::from(WORST_HEALTH + 1);
                self.relays.insert(own, Relay { asker: from, their_seq: seq, nack_at, forget_at });
                self.send(target, Body::Ping { seq: own }, out);
            }
            Body::Ack { seq } => {
                if let Some(r) = self.relays.remove(&seq) {
                    self.send(r.asker, Body::Ack { seq: r.their_seq }, out);
                } else if let Some(p) = &mut self.probe
                    && p.seq == seq
                {
                    p.answered = true;
                }
            }
            Body::Nack { seq } => {
                if let Some(p) = self.probe.as_mut().filter(|p| p.seq == seq) {
                    p.silent.retain(|&h| h != from);
                }
            }
            Body::Join => {
                let gossip = self.members.values().copied().chain([self.myself()]).collect();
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
                self.worse();
                self.spread(self.myself());
            }
            return;
        }
        match self.members.get(&update.id) {
            Some(old) if !update.overrides(old) => return self.confirm(update),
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
            let until = now + self.suspicion_timeout(0);
            self.suspects.insert(update.id, Suspicion { since: now, by: vec![update.by], until });
        }
        self.events.push(Event::Changed(update));
        self.spread(update);
    }

    /// Someone else has the same suspicion: less reason to wait. That is worth passing on too.
    fn confirm(&mut self, update: Update) {
        let same = update.state == State::Suspect && self.members[&update.id].incarnation == update.incarnation;
        let Some(s) = self.suspects.get(&update.id).filter(|_| same && self.config.lifeguard.suspicion) else { return };
        if s.by.len() > CONFIRMATIONS || s.by.contains(&update.by) {
            return;
        }
        let until = s.since + self.suspicion_timeout(s.by.len());
        let s = self.suspects.get_mut(&update.id).unwrap();
        s.by.push(update.by);
        s.until = until;
        self.rumors.push(Rumor { update, sent: 0 });
    }

    fn size(&self) -> f64 {
        1.0 + self.members.values().filter(|m| m.state != State::Faulty).count() as f64
    }

    fn suspicion_timeout(&self, confirmations: usize) -> Time {
        let alpha = self.config.suspicion.unwrap_or(0.0);
        let shortest = alpha * self.size().log10().max(1.0) * self.config.period as f64;
        // A group can be too small for that many confirmations.
        if !self.config.lifeguard.suspicion || self.size() < CONFIRMATIONS as f64 + 2.0 {
            return shortest as Time;
        }
        let agreement = (confirmations as f64 + 1.0).ln() / (CONFIRMATIONS as f64 + 1.0).ln();
        (shortest * (LONGEST - (LONGEST - 1.0) * agreement)) as Time
    }

    fn spread(&mut self, update: Update) {
        self.rumors.retain(|r| r.update.id != update.id);
        self.rumors.push(Rumor { update, sent: 0 });
    }

    /// Those that went out least go first, and each goes out a limited number of times.
    fn send(&mut self, to: Id, body: Body, out: &mut Out) {
        self.rumors.sort_by_key(|r| r.sent);
        let mut gossip = Vec::new();
        let ping = matches!(body, Body::Ping { .. });
        if self.config.lifeguard.buddy && ping && self.state_of(to) == Some(State::Suspect) {
            gossip.push(Update { by: self.id, ..self.members[&to] });
        }
        for r in self.rumors.iter_mut().take(self.config.piggyback.saturating_sub(gossip.len())) {
            r.sent += 1;
            gossip.push(r.update);
        }
        out.push((to, Message { from: self.id, body, gossip }));
        let limit = (self.config.lambda * self.size().log2()).ceil() as u32;
        self.rumors.retain(|r| r.sent < limit);
    }

    fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }
}
