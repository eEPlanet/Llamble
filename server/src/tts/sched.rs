//! The speech engine's scheduler: one queue for everything that wants the engine, in four
//! classes, with fair share between matches and the owner's priorities. Pure logic (no I/O),
//! so it's tested here.
//!
//! Classes, highest first (with "games first"; "Llamble first" swaps the first two):
//!   1. game lines due now (`say` with priority "now", or a `play` waiting on its clip)
//!   2. live Llamble AI speech ("Hey Llamble" answers)
//!   3. game lines made ahead (`say` with priority "ahead")
//!   4. background (voicemail greetings, "Hear it" previews); one waiting longer than
//!      `age_promote_ms` moves up beside class 3, so it's never starved
//!   5. warm-up (a game's fixed lines made into the shared cache after an install); always
//!      last, and the warm-up only asks when nothing else is waiting (`idle`)
//!
//! The owner's max share for games: while Llamble's own speech waits and games used more than
//! that share of the engine in the last `window_ms`, Llamble's speech goes next.
//!
//! Within a class, game lines go to the match that used the engine least in the window (fair
//! share), then the earliest "needed by" (`need_by`, lines made ahead), then oldest first. A
//! line past its need_by stays queued (it still plays when ready); only `deadline` drops one.
//!
//! The engine's real speed is measured on every job (real-time factor: engine time / audio
//! length). It's smoothed, and with no new measurements it drifts back toward the normal speed
//! (half-life `recover_ms`), so a busy spell ends by itself.
use std::collections::{HashMap, VecDeque};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Class {
    GameNow,
    Live,
    GameAhead,
    Background,
    Warm,
}

impl Class {
    pub fn is_game(self) -> bool {
        matches!(self, Class::GameNow | Class::GameAhead)
    }
    pub fn name(self) -> &'static str {
        match self {
            Class::GameNow => "game_now",
            Class::Live => "live",
            Class::GameAhead => "game_ahead",
            Class::Background => "background",
            Class::Warm => "warm",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Job {
    pub id: u64,
    pub class: Class,
    /// the match a game line belongs to (fair share and budgets)
    pub owner: Option<String>,
    /// expected engine time (ms)
    pub est_ms: i64,
    pub enq: i64,
    /// dropped (late) if it hasn't started by then
    pub deadline: Option<i64>,
    /// wanted by then (made-ahead lines): earliest first within a match; never dropped for it
    pub need_by: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct Policy {
    pub games_first: bool,
    /// 0.1..=1.0
    pub games_max_share: f64,
    pub window_ms: i64,
    pub age_promote_ms: i64,
}

impl Default for Policy {
    fn default() -> Self {
        Policy { games_first: true, games_max_share: 0.7, window_ms: 60_000, age_promote_ms: 20_000 }
    }
}

/// Real-time factor below this: fast enough for lines due now.
pub const FAST_RTF: f64 = 0.8;
/// Above this the engine can't keep up with speech as it's needed.
pub const SLOW_RTF: f64 = 1.0;
/// What a fresh engine is assumed to run at (and what it drifts back to).
pub const BASE_RTF: f64 = 0.5;
/// Audio per character of text (ms), for estimates.
pub const MS_PER_CHAR: f64 = 65.0;
/// Fixed cost of a job (ms), for estimates.
pub const JOB_OVERHEAD_MS: f64 = 150.0;
/// Live speech waiting longer than this falls back.
pub const LIVE_MAX_WAIT_MS: i64 = 4_000;
/// Lines due now waiting longer than this: not "fast".
pub const NOW_MAX_WAIT_MS: i64 = 3_000;
/// Game lines due now queued beyond this: games are told the engine isn't available for now.
pub const GAME_MAX_BACKLOG_MS: i64 = 30_000;
/// Game lines made ahead queued beyond this (batches, a question bank): the same. Made-ahead
/// work never holds up lines due now, so it may be longer.
pub const GAME_AHEAD_MAX_BACKLOG_MS: i64 = 180_000;

#[derive(Clone, Debug)]
pub struct Rtf {
    ewma: Option<f64>,
    last_at: i64,
    pub recover_ms: i64,
}

impl Rtf {
    pub fn new(recover_ms: i64) -> Self {
        Rtf { ewma: None, last_at: 0, recover_ms: recover_ms.max(1) }
    }
    pub fn add(&mut self, now: i64, rtf: f64) {
        if !rtf.is_finite() || rtf < 0.0 {
            return;
        }
        let cur = self.effective(now);
        self.ewma = Some(match self.ewma {
            None => rtf,
            Some(_) => 0.5 * cur + 0.5 * rtf,
        });
        self.last_at = now;
    }
    /// The smoothed factor now, drifting back toward BASE_RTF while nothing is measured.
    pub fn effective(&self, now: i64) -> f64 {
        match self.ewma {
            None => BASE_RTF,
            Some(e) => {
                let age = (now - self.last_at).max(0) as f64;
                let keep = 0.5f64.powf(age / self.recover_ms as f64);
                BASE_RTF + (e - BASE_RTF) * keep
            }
        }
    }
    pub fn measured(&self) -> bool {
        self.ewma.is_some()
    }
}

/// What the engine can do right now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Health {
    pub rtf: f64,
    /// lines due now can be spoken about as fast as they're asked for
    pub fast: bool,
    /// live Llamble AI speech should use this engine (else it falls back)
    pub live_ok: bool,
    /// games may ask for more (the backlog isn't too long)
    pub games_ok: bool,
}

pub struct Sched {
    pub policy: Policy,
    queue: Vec<Job>,
    /// finished work in the window: (end, game?, owner, ms)
    used: VecDeque<(i64, bool, Option<String>, i64)>,
    running: Option<(Job, i64)>,
    pub rtf: Rtf,
}

impl Sched {
    pub fn new(policy: Policy, recover_ms: i64) -> Self {
        Sched { policy, queue: vec![], used: VecDeque::new(), running: None, rtf: Rtf::new(recover_ms) }
    }

    /// Engine time a line of `chars` characters is expected to take now.
    pub fn estimate(&self, now: i64, chars: usize) -> i64 {
        (chars as f64 * MS_PER_CHAR * self.rtf.effective(now) + JOB_OVERHEAD_MS).round() as i64
    }

    pub fn push(&mut self, job: Job) {
        self.queue.push(job);
    }

    pub fn len(&self) -> usize {
        self.queue.len()
    }

    pub fn queued(&self) -> impl Iterator<Item = &Job> {
        self.queue.iter()
    }

    pub fn running(&self) -> Option<&Job> {
        self.running.as_ref().map(|(j, _)| j)
    }

    /// Take a job out of the queue (cancel). Not the running one.
    pub fn remove(&mut self, id: u64) -> Option<Job> {
        let i = self.queue.iter().position(|j| j.id == id)?;
        Some(self.queue.remove(i))
    }

    /// Change a queued job's class (a line made ahead that's now due, say).
    pub fn reclass(&mut self, id: u64, class: Class, deadline: Option<i64>) -> bool {
        match self.queue.iter_mut().find(|j| j.id == id) {
            Some(j) => {
                j.class = class;
                if deadline.is_some() {
                    j.deadline = deadline;
                }
                true
            }
            None => false,
        }
    }

    /// A line wanted sooner (another line rode along with an earlier need_by): the earlier wins.
    pub fn need_by(&mut self, id: u64, need_by: i64) -> bool {
        match self.queue.iter_mut().find(|j| j.id == id) {
            Some(j) => {
                j.need_by = Some(j.need_by.map_or(need_by, |n| n.min(need_by)));
                true
            }
            None => false,
        }
    }

    /// Nothing queued and nothing running (the warm-up only asks then).
    pub fn idle(&self) -> bool {
        self.queue.is_empty() && self.running.is_none()
    }

    /// Every queued job of a match (it closed).
    pub fn remove_owner(&mut self, owner: &str) -> Vec<Job> {
        let (gone, keep): (Vec<Job>, Vec<Job>) = self.queue.drain(..).partition(|j| j.owner.as_deref() == Some(owner));
        self.queue = keep;
        gone
    }

    /// Jobs whose deadline passed before they started (late).
    pub fn expired(&mut self, now: i64) -> Vec<Job> {
        let (gone, keep): (Vec<Job>, Vec<Job>) = self.queue.drain(..).partition(|j| j.deadline.map(|d| d < now).unwrap_or(false));
        self.queue = keep;
        gone
    }

    fn trim(&mut self, now: i64) {
        let from = now - self.policy.window_ms;
        while self.used.front().map(|u| u.0 < from).unwrap_or(false) {
            self.used.pop_front();
        }
    }

    /// Engine ms in the window: (games, everything), the running job counted so far.
    pub fn usage(&self, now: i64) -> (i64, i64) {
        let from = now - self.policy.window_ms;
        let mut g = 0;
        let mut all = 0;
        for (end, game, _, ms) in &self.used {
            if *end >= from {
                all += ms;
                if *game {
                    g += ms;
                }
            }
        }
        if let Some((j, start)) = &self.running {
            let ms = (now - start).max(0);
            all += ms;
            if j.class.is_game() {
                g += ms;
            }
        }
        (g, all)
    }

    /// Engine ms one match used in the window (and its running job).
    pub fn match_used(&self, now: i64, owner: &str) -> i64 {
        let from = now - self.policy.window_ms;
        let mut ms: i64 = self.used.iter().filter(|u| u.0 >= from && u.2.as_deref() == Some(owner)).map(|u| u.3).sum();
        if let Some((j, start)) = &self.running {
            if j.owner.as_deref() == Some(owner) {
                ms += (now - start).max(0);
            }
        }
        ms
    }

    fn games_over_share(&self, now: i64) -> bool {
        if self.policy.games_max_share >= 1.0 {
            return false;
        }
        let (g, all) = self.usage(now);
        all > 0 && (g as f64) / (all as f64) >= self.policy.games_max_share
    }

    fn tier(&self, j: &Job, now: i64, cap: bool) -> i32 {
        let gf = self.policy.games_first;
        let t = match j.class {
            Class::GameNow => {
                if gf {
                    0
                } else {
                    1
                }
            }
            Class::Live => {
                if gf {
                    1
                } else {
                    0
                }
            }
            Class::GameAhead => 2,
            Class::Background => {
                if now - j.enq >= self.policy.age_promote_ms {
                    2
                } else {
                    3
                }
            }
            Class::Warm => 4,
        };
        // over their share while Llamble's speech waits: it goes first
        if cap && j.class == Class::Live {
            return -1;
        }
        t
    }

    /// Queue order now (the next job first).
    fn ranked(&self, now: i64) -> Vec<usize> {
        let live_waiting = self.queue.iter().any(|j| j.class == Class::Live);
        let cap = live_waiting && self.games_over_share(now);
        let mut idx: Vec<usize> = (0..self.queue.len()).collect();
        let mut share: HashMap<&str, i64> = HashMap::new();
        for j in &self.queue {
            if let Some(o) = j.owner.as_deref() {
                share.entry(o).or_insert_with(|| self.match_used(now, o));
            }
        }
        idx.sort_by_key(|&i| {
            let j = &self.queue[i];
            let fair = if j.class.is_game() { j.owner.as_deref().and_then(|o| share.get(o).copied()).unwrap_or(0) } else { 0 };
            (self.tier(j, now, cap), fair, j.need_by.unwrap_or(i64::MAX), j.enq, j.id)
        });
        idx
    }

    /// When every queued (and the running) job of `owner` should be done, from now (ms), in
    /// the queue's order as it stands. 0: nothing of theirs is waiting.
    pub fn eta_owner(&self, now: i64, owner: &str) -> i64 {
        let mut t: i64 = 0;
        let mut last: i64 = 0;
        if let Some((j, start)) = &self.running {
            t = (j.est_ms - (now - start)).max(0);
            if j.owner.as_deref() == Some(owner) {
                last = t;
            }
        }
        for i in self.ranked(now) {
            let j = &self.queue[i];
            t += j.est_ms;
            if j.owner.as_deref() == Some(owner) {
                last = t;
            }
        }
        last
    }

    /// The next job, now running.
    pub fn start(&mut self, now: i64) -> Option<Job> {
        if self.running.is_some() {
            return None;
        }
        let first = *self.ranked(now).first()?;
        let j = self.queue.remove(first);
        self.running = Some((j.clone(), now));
        Some(j)
    }

    /// The running job finished. `audio_ms`: the length of what it made (a speed measurement).
    pub fn finish(&mut self, now: i64, audio_ms: Option<i64>) -> Option<(Job, i64)> {
        let (j, start) = self.running.take()?;
        let ms = (now - start).max(0);
        self.used.push_back((now, j.class.is_game(), j.owner.clone(), ms));
        self.trim(now);
        if let Some(a) = audio_ms.filter(|a| *a > 0) {
            self.rtf.add(now, ms as f64 / a as f64);
        }
        Some((j, ms))
    }

    /// How long a new job of this class would wait before it starts (ms).
    pub fn wait_for(&self, now: i64, class: Class, owner: Option<&str>) -> i64 {
        let probe = Job { id: u64::MAX, class, owner: owner.map(String::from), est_ms: 0, enq: now, deadline: None, need_by: None };
        let live_waiting = class == Class::Live || self.queue.iter().any(|j| j.class == Class::Live);
        let cap = live_waiting && self.games_over_share(now);
        let fair_of = |j: &Job| if j.class.is_game() { j.owner.as_deref().map(|o| self.match_used(now, o)).unwrap_or(0) } else { 0 };
        let key = |j: &Job| (self.tier(j, now, cap), fair_of(j), j.need_by.unwrap_or(i64::MAX), j.enq, j.id);
        let pk = key(&probe);
        let mut wait: i64 = self.queue.iter().filter(|j| key(j) < pk).map(|j| j.est_ms).sum();
        if let Some((j, start)) = &self.running {
            wait += (j.est_ms - (now - start)).max(0);
        }
        wait
    }

    pub fn health(&self, now: i64) -> Health {
        let rtf = self.rtf.effective(now);
        let now_wait = self.wait_for(now, Class::GameNow, None);
        let live_wait = self.wait_for(now, Class::Live, None);
        let backlog: i64 = self.queue.iter().filter(|j| j.class == Class::GameNow).map(|j| j.est_ms).sum();
        let ahead: i64 = self.queue.iter().filter(|j| j.class == Class::GameAhead).map(|j| j.est_ms).sum();
        Health {
            rtf,
            fast: rtf < FAST_RTF && now_wait <= NOW_MAX_WAIT_MS,
            live_ok: rtf < SLOW_RTF && live_wait <= LIVE_MAX_WAIT_MS,
            games_ok: rtf < 2.0 * SLOW_RTF && backlog <= GAME_MAX_BACKLOG_MS && ahead <= GAME_AHEAD_MAX_BACKLOG_MS,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: u64, class: Class, owner: Option<&str>, enq: i64) -> Job {
        Job { id, class, owner: owner.map(String::from), est_ms: 1000, enq, deadline: None, need_by: None }
    }

    fn order(s: &mut Sched, now: i64) -> Vec<u64> {
        let mut out = vec![];
        while let Some(j) = s.start(now) {
            out.push(j.id);
            s.finish(now, None);
        }
        out
    }

    #[test]
    fn priority_order_games_first() {
        let mut s = Sched::new(Policy { games_max_share: 1.0, ..Default::default() }, 30_000);
        s.push(job(1, Class::Background, None, 0));
        s.push(job(2, Class::GameAhead, Some("m"), 0));
        s.push(job(3, Class::Live, None, 0));
        s.push(job(4, Class::GameNow, Some("m"), 0));
        assert_eq!(order(&mut s, 10), vec![4, 3, 2, 1]);
    }

    #[test]
    fn priority_order_llamble_first() {
        let mut s = Sched::new(Policy { games_first: false, games_max_share: 1.0, ..Default::default() }, 30_000);
        s.push(job(1, Class::Background, None, 0));
        s.push(job(2, Class::GameAhead, Some("m"), 0));
        s.push(job(3, Class::Live, None, 0));
        s.push(job(4, Class::GameNow, Some("m"), 0));
        assert_eq!(order(&mut s, 10), vec![3, 4, 2, 1]);
    }

    #[test]
    fn fair_share_between_matches() {
        let mut s = Sched::new(Policy::default(), 30_000);
        // match a already used 5 s of engine time
        s.push(job(1, Class::GameNow, Some("a"), 0));
        s.start(0);
        s.finish(5_000, None);
        // a asked first, but b has used less
        s.push(job(2, Class::GameNow, Some("a"), 5_000));
        s.push(job(3, Class::GameNow, Some("b"), 5_001));
        assert_eq!(s.start(5_010).unwrap().id, 3);
        s.finish(5_500, None);
        assert_eq!(s.start(5_510).unwrap().id, 2);
    }

    #[test]
    fn games_share_cap_lets_llamble_speak() {
        let mut s = Sched::new(Policy { games_max_share: 0.5, ..Default::default() }, 30_000);
        // games used the whole window so far
        s.push(job(1, Class::GameNow, Some("a"), 0));
        s.start(0);
        s.finish(4_000, None);
        s.push(job(2, Class::GameNow, Some("a"), 4_000));
        s.push(job(3, Class::Live, None, 4_001));
        assert_eq!(s.start(4_010).unwrap().id, 3, "over their share: Llamble's speech goes first");
        s.finish(4_500, None);
        assert_eq!(s.start(4_510).unwrap().id, 2);
        // no cap (1.0): games first as usual
        let mut s = Sched::new(Policy { games_max_share: 1.0, ..Default::default() }, 30_000);
        s.push(job(1, Class::GameNow, Some("a"), 0));
        s.start(0);
        s.finish(4_000, None);
        s.push(job(2, Class::GameNow, Some("a"), 4_000));
        s.push(job(3, Class::Live, None, 4_001));
        assert_eq!(s.start(4_010).unwrap().id, 2);
    }

    #[test]
    fn background_ages_up() {
        let mut s = Sched::new(Policy::default(), 30_000);
        s.push(job(1, Class::Background, None, 0));
        s.push(job(2, Class::GameAhead, Some("a"), 25_000));
        assert_eq!(s.start(25_001).unwrap().id, 1, "waited past age_promote_ms: beside made-ahead lines, and older");
    }

    #[test]
    fn deadlines_expire() {
        let mut s = Sched::new(Policy::default(), 30_000);
        let mut j = job(1, Class::GameNow, Some("a"), 0);
        j.deadline = Some(500);
        s.push(j);
        s.push(job(2, Class::GameAhead, Some("a"), 0));
        assert!(s.expired(400).is_empty());
        let gone = s.expired(600);
        assert_eq!(gone.iter().map(|j| j.id).collect::<Vec<_>>(), vec![1]);
        assert_eq!(s.len(), 1);
        assert_eq!(s.remove_owner("a").len(), 1);
        assert_eq!(s.len(), 0);
    }

    #[test]
    fn slow_engine_falls_back_and_recovers() {
        let mut s = Sched::new(Policy::default(), 10_000);
        assert!(s.health(0).live_ok && s.health(0).fast, "a fresh engine is assumed fast");
        // 2 s of audio took 4 s: RTF 2
        s.push(job(1, Class::GameAhead, Some("a"), 0));
        s.start(0);
        s.finish(4_000, Some(2_000));
        let h = s.health(4_000);
        assert!(!h.live_ok && !h.fast, "{h:?}");
        // nothing measured for a while: drifts back to normal
        let h = s.health(4_000 + 60_000);
        assert!(h.live_ok && h.fast, "{h:?}");
        // a fast measurement recovers sooner
        s.push(job(2, Class::GameAhead, Some("a"), 5_000));
        s.start(5_000);
        s.finish(5_300, Some(3_000));
        s.push(job(3, Class::GameAhead, Some("a"), 5_300));
        s.start(5_300);
        s.finish(5_600, Some(3_000));
        assert!(s.health(5_600).rtf < 1.0);
    }

    #[test]
    fn long_queue_means_live_waits_too_long() {
        let mut s = Sched::new(Policy { games_max_share: 1.0, ..Default::default() }, 30_000);
        for i in 0..6 {
            s.push(job(i, Class::GameNow, Some("a"), 0));
        }
        // six 1 s lines due now go before Llamble (games first)
        assert_eq!(s.wait_for(10, Class::Live, None), 6_000);
        assert!(!s.health(10).live_ok);
        assert!(!s.health(10).fast);
        // Llamble first: it'd go next
        s.policy.games_first = false;
        assert_eq!(s.wait_for(10, Class::Live, None), 0);
        assert!(s.health(10).live_ok);
    }

    #[test]
    fn estimate_follows_speed() {
        let mut s = Sched::new(Policy::default(), 1_000_000);
        let fast = s.estimate(0, 100);
        s.push(job(1, Class::Live, None, 0));
        s.start(0);
        s.finish(8_000, Some(4_000));
        assert!(s.estimate(8_000, 100) > fast * 3);
    }

    #[test]
    fn reclass_moves_a_line_up() {
        let mut s = Sched::new(Policy::default(), 30_000);
        s.push(job(1, Class::GameAhead, Some("a"), 0));
        s.push(job(2, Class::Live, None, 1));
        assert!(s.reclass(1, Class::GameNow, Some(9_999)));
        assert_eq!(s.start(10).unwrap().id, 1);
    }

    #[test]
    fn need_by_orders_made_ahead_lines() {
        let mut s = Sched::new(Policy { games_max_share: 1.0, ..Default::default() }, 30_000);
        let mut a = job(1, Class::GameAhead, Some("m"), 0);
        a.need_by = Some(9_000);
        let b = job(2, Class::GameAhead, Some("m"), 1);
        let mut c = job(3, Class::GameAhead, Some("m"), 2);
        c.need_by = Some(3_000);
        let mut d = job(4, Class::GameAhead, Some("m"), 3);
        d.need_by = Some(6_000);
        for j in [a, b, c, d] {
            s.push(j);
        }
        // a line due now and Llamble's answers still go first (the classes)
        s.push(job(5, Class::GameNow, Some("m"), 10));
        s.push(job(6, Class::Live, None, 10));
        // earliest need_by first, then the ones with none (oldest first)
        assert_eq!(order(&mut s, 20), vec![5, 6, 3, 4, 1, 2]);
    }

    #[test]
    fn need_by_stays_under_fair_share() {
        let mut s = Sched::new(Policy::default(), 30_000);
        // match a used 5 s already
        s.push(job(1, Class::GameAhead, Some("a"), 0));
        s.start(0);
        s.finish(5_000, None);
        let mut x = job(2, Class::GameAhead, Some("a"), 5_000);
        x.need_by = Some(5_500);
        s.push(x);
        s.push(job(3, Class::GameAhead, Some("b"), 5_001));
        assert_eq!(s.start(5_010).unwrap().id, 3, "b has used less: it goes first even with no need_by");
    }

    #[test]
    fn past_need_by_still_runs_and_earlier_wins() {
        let mut s = Sched::new(Policy::default(), 30_000);
        let mut a = job(1, Class::GameAhead, Some("m"), 0);
        a.need_by = Some(100);
        s.push(a);
        s.push(job(2, Class::GameAhead, Some("m"), 0));
        assert!(s.expired(10_000).is_empty(), "missing need_by never drops a line");
        assert!(s.need_by(2, 50));
        assert!(s.need_by(2, 900), "a later need_by doesn't push it back");
        assert_eq!(s.start(10_000).unwrap().id, 2);
    }

    #[test]
    fn warm_goes_last_and_idle() {
        let mut s = Sched::new(Policy::default(), 30_000);
        assert!(s.idle());
        s.push(job(1, Class::Warm, None, 0));
        s.push(job(2, Class::Background, None, 100_000));
        assert!(!s.idle());
        assert_eq!(order(&mut s, 100_001), vec![2, 1]);
        assert!(s.idle());
        // warm-up isn't counted as games' backlog
        s.push(job(3, Class::Warm, None, 0));
        assert_eq!(s.wait_for(0, Class::GameAhead, Some("m")), 0);
    }

    #[test]
    fn eta_for_a_match() {
        let mut s = Sched::new(Policy { games_max_share: 1.0, ..Default::default() }, 30_000);
        assert_eq!(s.eta_owner(0, "m"), 0);
        s.push(job(1, Class::GameAhead, Some("m"), 0));
        s.push(job(2, Class::GameNow, Some("o"), 0));
        s.push(job(3, Class::Warm, None, 0));
        // o's line due now first (1 s), then m's (1 s)
        assert_eq!(s.eta_owner(0, "m"), 2_000);
        assert_eq!(s.eta_owner(0, "o"), 1_000);
        s.start(0);
        assert_eq!(s.eta_owner(500, "m"), 1_500, "the running job's time left counts");
    }
}
