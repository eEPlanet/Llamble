//! Rules for game lines that don't need the engine: the text check for kids, the per-match
//! line rate, the engine-time budget, and the clip cache's key. Pure, tested here.
use std::collections::VecDeque;

/// Words a line must not have when a kid will hear it (whole words, after folding look-alike
/// characters). A short list on purpose: games are rated, and this only catches the obvious.
const NOT_FOR_KIDS: &[&str] = &[
    "fuck", "fucking", "fucker", "motherfucker", "shit", "shitty", "bullshit", "bitch", "bitches", "bastard", "asshole", "dick", "dickhead", "cock",
    "cunt", "pussy", "slut", "whore", "porn", "porno", "sex", "sexy", "nude", "naked", "rape", "raped", "nigger", "nigga", "faggot", "fag", "retard",
    "retarded", "kys", "suicide", "cocaine", "heroin", "meth",
];

fn fold(c: char) -> char {
    match c {
        '0' => 'o',
        '1' | '!' | '|' => 'i',
        '3' => 'e',
        '4' | '@' => 'a',
        '5' | '$' => 's',
        '7' => 't',
        _ => c.to_ascii_lowercase(),
    }
}

/// Fine for a kid to hear?
pub fn kid_safe(text: &str) -> bool {
    let folded: String = text.chars().map(fold).collect();
    let words: Vec<&str> = folded.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    if words.iter().any(|w| NOT_FOR_KIDS.contains(w)) {
        return false;
    }
    // spaced out: "f u c k"
    let joined: String = words.iter().filter(|w| w.len() == 1).copied().collect();
    !NOT_FOR_KIDS.iter().any(|b| b.len() >= 4 && joined.contains(b))
}

/// Text for speaking: one line, no control characters, capped at `max` characters.
/// None: empty, or longer than `max`.
pub fn clean_text(text: &str, max: usize) -> Result<String, &'static str> {
    let t: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    if t.is_empty() {
        return Err("empty");
    }
    if t.chars().count() > max {
        return Err("too_long");
    }
    Ok(t)
}

/// Lines a match may have made per minute (cached repeats are free).
pub struct LineGate {
    pub per_min: usize,
    times: VecDeque<i64>,
}

impl LineGate {
    pub fn new(per_min: usize) -> Self {
        LineGate { per_min, times: VecDeque::new() }
    }
    pub fn allow(&mut self, now: i64) -> bool {
        while self.times.front().map(|t| *t <= now - 60_000).unwrap_or(false) {
            self.times.pop_front();
        }
        if self.times.len() >= self.per_min {
            return false;
        }
        self.times.push_back(now);
        true
    }
}

/// Engine time a match may use (ms), counting what's queued as promised.
#[derive(Default)]
pub struct Budget {
    pub max_ms: i64,
    pub used_ms: i64,
    pub promised_ms: i64,
}

impl Budget {
    pub fn new(max_ms: i64) -> Self {
        Budget { max_ms, used_ms: 0, promised_ms: 0 }
    }
    /// Room for a line expected to take `est_ms`? (promised until it's done)
    pub fn reserve(&mut self, est_ms: i64) -> bool {
        if self.used_ms + self.promised_ms + est_ms > self.max_ms {
            return false;
        }
        self.promised_ms += est_ms;
        true
    }
    /// It finished (or was dropped: `spent_ms` 0).
    pub fn settle(&mut self, est_ms: i64, spent_ms: i64) {
        self.promised_ms = (self.promised_ms - est_ms).max(0);
        self.used_ms += spent_ms.max(0);
    }
    pub fn left(&self) -> bool {
        self.used_ms < self.max_ms
    }
}

/// The clip cache's key: the voice's fingerprint and the text.
pub fn cache_key(fingerprint: &str, text: &str) -> String {
    format!("{fingerprint}|{text}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kid_check() {
        assert!(kid_safe("Round two! Get ready, everyone."));
        assert!(kid_safe("The class assessment starts now"), "no false hits inside words");
        assert!(kid_safe("Sussex and Scunthorpe"));
        assert!(!kid_safe("What the fuck was that"));
        assert!(!kid_safe("you sh1t"));
        assert!(!kid_safe("f u c k"));
        assert!(!kid_safe("SEXY moves"));
    }

    #[test]
    fn text_rules() {
        assert_eq!(clean_text("  hi\nthere\t ", 200), Ok("hi there".into()));
        assert_eq!(clean_text("   ", 200), Err("empty"));
        assert_eq!(clean_text(&"a".repeat(201), 200), Err("too_long"));
        assert!(clean_text(&"é".repeat(200), 200).is_ok(), "characters, not bytes");
    }

    #[test]
    fn line_rate() {
        let mut g = LineGate::new(3);
        assert!(g.allow(0) && g.allow(1) && g.allow(2));
        assert!(!g.allow(3));
        assert!(g.allow(60_001), "a minute later");
    }

    #[test]
    fn budget() {
        let mut b = Budget::new(10_000);
        assert!(b.reserve(6_000));
        assert!(!b.reserve(6_000), "promised time counts");
        b.settle(6_000, 3_000);
        assert!(b.reserve(6_000));
        b.settle(6_000, 0);
        assert!(b.left());
        b.settle(0, 8_000);
        assert!(!b.left());
        assert!(!b.reserve(1));
    }
}
