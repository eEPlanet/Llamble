//! Tournaments Llamble runs inside a lobby, so the bracket looks the same in every game.
//! Single elimination or round robin, for two-player matches. The lobby starts each match
//! with exact players and slots; the referee's outcome is reported here and the bracket moves on.
//!
//! - Seeding: join order or random (the host picks).
//! - Single elimination: the bracket is the next power of two; top seeds get the byes.
//! - Round robin: everyone plays everyone once (circle method); odd counts sit out a round (a bye).
//! - Best of N: a match ends when someone has more than half of N wins. In single elimination a
//!   drawn game doesn't count (after N + 6 games the higher seed goes through); in round robin
//!   a match ends after N games and can be drawn.

use rand::seq::SliceRandom;
use serde_json::{json, Value};
use std::collections::HashMap;

#[derive(Clone)]
pub struct Match {
    pub round: usize,
    pub a: Option<String>,
    pub b: Option<String>,
    pub wins_a: u32,
    pub wins_b: u32,
    pub draws: u32,
    pub winner: Option<String>,
    pub done: bool,
    pub bye: bool,
    /// single elimination: where the winner goes (match, 0 = a / 1 = b)
    pub next: Option<(usize, usize)>,
}

impl Match {
    fn new(round: usize, a: Option<String>, b: Option<String>) -> Self {
        Match { round, a, b, wins_a: 0, wins_b: 0, draws: 0, winner: None, done: false, bye: false, next: None }
    }
    pub fn games(&self) -> u32 {
        self.wins_a + self.wins_b + self.draws
    }
}

pub struct Tournament {
    /// single | round_robin
    pub format: String,
    /// join | random
    pub seeding: String,
    pub best_of: u32,
    /// setup | running | done
    pub state: String,
    /// seeded order once running
    pub players: Vec<String>,
    pub names: HashMap<String, String>,
    pub matches: Vec<Match>,
    pub current: Option<usize>,
    pub champion: Option<String>,
}

pub const FORMATS: [&str; 2] = ["single", "round_robin"];
pub const SEEDINGS: [&str; 2] = ["join", "random"];
pub const BEST_OF: [u32; 4] = [1, 3, 5, 7];

/// Seed positions for a bracket of `size` (a power of two): 1 v 8, 4 v 5, 2 v 7, 3 v 6...
fn bracket_order(size: usize) -> Vec<usize> {
    let mut order = vec![0usize];
    while order.len() < size {
        let n = order.len() * 2;
        order = order.iter().flat_map(|&s| [s, n - 1 - s]).collect();
    }
    order
}

impl Tournament {
    pub fn new(format: &str, seeding: &str, best_of: u32) -> Self {
        Tournament {
            format: format.into(), seeding: seeding.into(), best_of, state: "setup".into(), players: vec![], names: HashMap::new(),
            matches: vec![], current: None, champion: None,
        }
    }

    pub fn running(&self) -> bool {
        self.state == "running"
    }

    /// Lock in the entrants (in join order) and build the bracket.
    pub fn start(&mut self, entrants: Vec<(String, String)>) {
        let mut players: Vec<String> = entrants.iter().map(|(u, _)| u.clone()).collect();
        if self.seeding == "random" {
            players.shuffle(&mut rand::thread_rng());
        }
        self.names = entrants.into_iter().collect();
        self.players = players;
        self.matches.clear();
        self.current = None;
        self.champion = None;
        if self.format == "round_robin" {
            self.build_round_robin();
        } else {
            self.build_single();
        }
        self.state = "running".into();
    }

    fn build_single(&mut self) {
        let n = self.players.len();
        let size = n.next_power_of_two().max(2);
        let order = bracket_order(size);
        let rounds = size.trailing_zeros() as usize;
        // matches round by round; round r has size / 2^(r+1)
        let mut first_of_round = vec![];
        for r in 0..rounds {
            first_of_round.push(self.matches.len());
            for _ in 0..(size >> (r + 1)) {
                self.matches.push(Match::new(r, None, None));
            }
        }
        for r in 0..rounds.saturating_sub(1) {
            let count = size >> (r + 1);
            for k in 0..count {
                self.matches[first_of_round[r] + k].next = Some((first_of_round[r + 1] + k / 2, k % 2));
            }
        }
        for k in 0..size / 2 {
            let seat = |i: usize| self.players.get(order[i]).cloned();
            let (a, b) = (seat(2 * k), seat(2 * k + 1));
            let m = &mut self.matches[k];
            m.a = a;
            m.b = b;
        }
        // byes: the lone player goes straight through
        for k in 0..size / 2 {
            let m = &self.matches[k];
            if m.a.is_some() != m.b.is_some() {
                let w = m.a.clone().or(m.b.clone());
                self.matches[k].bye = true;
                self.finish(k, w);
            }
        }
    }

    fn build_round_robin(&mut self) {
        let mut p: Vec<Option<String>> = self.players.iter().cloned().map(Some).collect();
        if p.len() % 2 == 1 {
            p.push(None);
        }
        let n = p.len();
        for r in 0..n - 1 {
            for i in 0..n / 2 {
                let (a, b) = (p[i].clone(), p[n - 1 - i].clone());
                let mut m = Match::new(r, a.clone(), b.clone());
                if a.is_none() || b.is_none() {
                    // sitting this round out
                    m.a = a.or(b);
                    m.b = None;
                    m.bye = true;
                    m.done = true;
                }
                self.matches.push(m);
            }
            // keep the first fixed, turn the rest
            let last = p.pop().unwrap();
            p.insert(1, last);
        }
    }

    fn need(&self) -> u32 {
        self.best_of / 2 + 1
    }

    /// A match is decided: record the winner and move them on (single elimination).
    fn finish(&mut self, i: usize, winner: Option<String>) {
        let m = &mut self.matches[i];
        m.done = true;
        m.winner = winner.clone();
        if let (Some((n, side)), Some(w)) = (m.next, winner) {
            if side == 0 {
                self.matches[n].a = Some(w);
            } else {
                self.matches[n].b = Some(w);
            }
        }
        if self.current == Some(i) {
            self.current = None;
        }
    }

    /// One game of the current match ended. `winner` None is a draw.
    pub fn report(&mut self, winner: Option<&str>) {
        let Some(i) = self.current else { return };
        let need = self.need();
        let cap = if self.format == "single" { self.best_of + 6 } else { self.best_of };
        let m = &mut self.matches[i];
        match winner {
            Some(w) if m.a.as_deref() == Some(w) => m.wins_a += 1,
            Some(w) if m.b.as_deref() == Some(w) => m.wins_b += 1,
            _ => m.draws += 1,
        }
        let decided = m.wins_a >= need || m.wins_b >= need || m.games() >= cap;
        if decided {
            let w = if m.wins_a > m.wins_b {
                m.a.clone()
            } else if m.wins_b > m.wins_a {
                m.b.clone()
            } else if self.format == "single" {
                m.a.clone()
            } else {
                None
            };
            self.finish(i, w);
        }
    }

    /// The next match to play (the current one if it isn't over). Players who left the
    /// lobby lose by walkover. None when the tournament is over.
    pub fn next_match(&mut self, present: impl Fn(&str) -> bool) -> Option<usize> {
        if !self.running() {
            return None;
        }
        if let Some(c) = self.current {
            if !self.matches[c].done {
                return Some(c);
            }
        }
        loop {
            let Some(i) = self.matches.iter().position(|m| !m.done && m.a.is_some() && m.b.is_some()) else { break };
            let (a, b) = (self.matches[i].a.clone().unwrap(), self.matches[i].b.clone().unwrap());
            match (present(&a), present(&b)) {
                (true, true) => {
                    self.current = Some(i);
                    return Some(i);
                }
                (false, true) => self.finish(i, Some(b)),
                (true, false) => self.finish(i, Some(a)),
                (false, false) => self.finish(i, Some(a)),
            }
        }
        if self.matches.iter().all(|m| m.done) {
            self.state = "done".into();
            self.champion = self.leader();
        }
        None
    }

    /// Players knocked out (single elimination).
    pub fn out(&self) -> Vec<String> {
        if self.format != "single" {
            return vec![];
        }
        self.matches
            .iter()
            .filter(|m| m.done && !m.bye)
            .filter_map(|m| if m.winner == m.a { m.b.clone() } else { m.a.clone() })
            .collect()
    }

    /// Round robin points: 1 a match won, a half for a drawn one.
    fn points(&self) -> Vec<(String, f64, u32, u32, u32)> {
        let mut rows: Vec<(String, f64, u32, u32, u32)> = self.players.iter().map(|p| (p.clone(), 0.0, 0, 0, 0)).collect();
        for m in self.matches.iter().filter(|m| m.done && !m.bye) {
            for (who, won) in [(&m.a, m.winner.is_some() && m.winner == m.a), (&m.b, m.winner.is_some() && m.winner == m.b)] {
                if let Some(r) = rows.iter_mut().find(|r| Some(&r.0) == who.as_ref()) {
                    if won {
                        r.1 += 1.0;
                        r.2 += 1;
                    } else if m.winner.is_none() {
                        r.1 += 0.5;
                        r.4 += 1;
                    } else {
                        r.3 += 1;
                    }
                }
            }
        }
        rows
    }

    fn leader(&self) -> Option<String> {
        if self.format == "single" {
            return self.matches.last().and_then(|m| m.winner.clone());
        }
        let rows = self.points();
        let best = rows.iter().map(|r| r.1).fold(f64::MIN, f64::max);
        rows.into_iter().find(|r| r.1 == best).map(|r| r.0)
    }

    pub fn json(&self) -> Value {
        let name = |u: &Option<String>| u.as_ref().map(|u| self.names.get(u).cloned().unwrap_or_default());
        let matches: Vec<Value> = self
            .matches
            .iter()
            .enumerate()
            .map(|(i, m)| {
                json!({
                    "id": i, "round": m.round, "a": m.a, "b": m.b, "a_name": name(&m.a), "b_name": name(&m.b),
                    "wins_a": m.wins_a, "wins_b": m.wins_b, "draws": m.draws, "winner": m.winner,
                    "state": if m.bye { "bye" } else if m.done { "done" } else if self.current == Some(i) { "playing" } else { "waiting" },
                })
            })
            .collect();
        let next = self.current.and_then(|c| self.matches.iter().enumerate().skip(c + 1).find(|(_, m)| !m.done && !m.bye).map(|(i, _)| i));
        let mut out = json!({
            "format": self.format, "seeding": self.seeding, "best_of": self.best_of, "state": self.state,
            "players": self.players.iter().map(|p| json!({ "user": p, "name": self.names.get(p) })).collect::<Vec<_>>(),
            "matches": matches, "current": self.current, "next": next, "champion": self.champion, "out": self.out(),
            "rounds": self.matches.iter().map(|m| m.round + 1).max().unwrap_or(0),
        });
        if self.format == "round_robin" {
            let mut rows = self.points();
            rows.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            out["standings"] = rows.into_iter().map(|r| json!({ "user": r.0, "name": self.names.get(&r.0), "points": r.1, "won": r.2, "lost": r.3, "drawn": r.4 })).collect();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entrants(n: usize) -> Vec<(String, String)> {
        (0..n).map(|i| (format!("u{i}"), format!("P{i}"))).collect()
    }

    #[test]
    fn single_with_a_bye() {
        let mut t = Tournament::new("single", "join", 1);
        t.start(entrants(3));
        // seed 1 has the bye; 2 v 3 plays first
        let i = t.next_match(|_| true).unwrap();
        assert_eq!((t.matches[i].a.as_deref(), t.matches[i].b.as_deref()), (Some("u1"), Some("u2")));
        t.report(Some("u2"));
        let f = t.next_match(|_| true).unwrap();
        assert_eq!((t.matches[f].a.as_deref(), t.matches[f].b.as_deref()), (Some("u0"), Some("u2")));
        t.report(Some("u0"));
        assert!(t.next_match(|_| true).is_none());
        assert_eq!(t.champion.as_deref(), Some("u0"));
        assert_eq!(t.state, "done");
    }

    #[test]
    fn round_robin_three() {
        let mut t = Tournament::new("round_robin", "join", 1);
        t.start(entrants(3));
        let mut played = 0;
        while let Some(i) = t.next_match(|_| true) {
            let a = t.matches[i].a.clone().unwrap();
            t.report(Some(&a));
            played += 1;
        }
        assert_eq!(played, 3);
        assert_eq!(t.matches.iter().filter(|m| m.bye).count(), 3);
        assert!(t.champion.is_some());
    }
}
