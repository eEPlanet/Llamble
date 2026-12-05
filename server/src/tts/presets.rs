//! Voice presets: what a voice sounds like, for the speech engine.
//!
//! A preset is a built-in voice, a description ("an excited sports announcer"), or a cloned
//! voice (a recording someone has permission to use), plus how it speaks: an instruction,
//! emotion, style, dialect, language, speed, pitch, volume, and which inline tags
//! (`[Laughter]`) it may use. Each has a test line for "Hear it".
//!
//! Where they come from: Llamble's own defaults (below), the instance's (admins), a server's
//! (its managers), each person's own, and a game's package (manifest `voices`; a game's
//! `voice_style` may lock one of its own). Kids only see kid-safe presets; Llamble's defaults
//! are kid-safe.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Preset {
    pub id: String,
    pub name: String,
    /// builtin | description | clone
    pub mode: String,
    /// builtin: the model's voice (US_Emma, UK_George, UK_Charlotte)
    pub voice: String,
    /// description: what the voice should sound like
    pub description: String,
    /// clone: the recording (a file on this Llamble) and what's said in it
    pub clone_file: String,
    pub clone_text: String,
    /// free-form delivery ("whisper it, like a secret")
    pub instruction: String,
    /// neutral | happy | sad | angry | fearful | disgusted | surprised
    pub emotion: String,
    pub style: String,
    /// "" | chuanyu | cantonese
    pub dialect: String,
    /// en, zh, ja, ko, de, fr, es ("" = automatic)
    pub language: String,
    /// 0.5..2.0 (1 = normal)
    pub speed: f64,
    /// -1 low, 0 normal, 1 high
    pub pitch: i64,
    pub volume: i64,
    /// inline tags it may say ([Laughter]); others are taken out of the text
    pub allowed_tags: Vec<String>,
    pub test_line: String,
    /// Kokoro's voice when the light voice speaks for it (fallback)
    pub kokoro_voice: i64,
    pub kid_safe: bool,
}

impl Default for Preset {
    fn default() -> Self {
        Preset {
            id: String::new(),
            name: String::new(),
            mode: "builtin".into(),
            voice: "US_Emma".into(),
            description: String::new(),
            clone_file: String::new(),
            clone_text: String::new(),
            instruction: String::new(),
            emotion: String::new(),
            style: String::new(),
            dialect: String::new(),
            language: String::new(),
            speed: 1.0,
            pitch: 0,
            volume: 0,
            allowed_tags: vec![],
            test_line: "Hello! This is how I sound.".into(),
            kokoro_voice: 0,
            kid_safe: true,
        }
    }
}

pub const BUILTIN_VOICES: &[(&str, &str)] = &[("US_Emma", "Emma (American)"), ("UK_George", "George (British)"), ("UK_Charlotte", "Charlotte (British)")];
pub const EMOTIONS: &[(&str, &str)] =
    &[("neutral", "中性"), ("happy", "高兴"), ("sad", "悲伤"), ("angry", "愤怒"), ("fearful", "恐惧"), ("disgusted", "厌恶"), ("surprised", "惊讶")];
pub const DIALECTS: &[(&str, &str)] = &[("chuanyu", "chuanyu dialect"), ("cantonese", "cantonese")];
pub const LANGUAGES: &[&str] = &["en", "zh", "ja", "ko", "de", "fr", "es"];

/// Llamble's defaults (every instance has them; kid-safe).
pub fn defaults() -> Vec<Preset> {
    let p = |id: &str, name: &str, f: &dyn Fn(&mut Preset)| {
        let mut x = Preset { id: id.into(), name: name.into(), ..Default::default() };
        f(&mut x);
        x
    };
    vec![
        p("narrator", "Narrator", &|x| {
            x.voice = "UK_George".into();
            x.test_line = "Long ago, in a quiet valley, a small town kept a big secret.".into();
            x.kokoro_voice = 9;
        }),
        p("announcer", "Announcer", &|x| {
            x.mode = "description".into();
            x.description = "An energetic sports announcer, loud, excited and fast-paced, with a big stadium voice.".into();
            x.test_line = "And here they come, down the final stretch, it's going to be close!".into();
            x.kokoro_voice = 6;
        }),
        p("calm", "Calm assistant", &|x| {
            x.voice = "US_Emma".into();
            x.test_line = "Hi! I'm here whenever you need me. Just ask.".into();
            x.kokoro_voice = 6;
        }),
        p("storyteller", "Storyteller", &|x| {
            x.voice = "UK_Charlotte".into();
            x.instruction = "Warm and expressive, like reading a bedtime story.".into();
            x.test_line = "Once upon a time, a little fox found a door in the old oak tree.".into();
            x.kokoro_voice = 7;
        }),
        p("robot", "Robot", &|x| {
            x.mode = "description".into();
            x.description = "A flat, monotone robot voice, evenly paced and a little metallic.".into();
            x.test_line = "Greetings, human. All systems are working normally.".into();
            x.kokoro_voice = 5;
        }),
    ]
}

pub fn default_by_id(id: &str) -> Option<Preset> {
    defaults().into_iter().find(|p| p.id == id)
}

fn short(s: &str, n: usize) -> String {
    s.trim().chars().filter(|c| !c.is_control()).take(n).collect()
}

/// Tidy a preset from outside (an admin, a person, a game package): known values, capped.
pub fn clean(v: &Value) -> Result<Preset, String> {
    let mut p: Preset = serde_json::from_value(v.clone()).map_err(|e| format!("bad preset: {e}"))?;
    p.id = p.id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(40).collect();
    p.name = short(&p.name, 60);
    if p.name.is_empty() {
        p.name = if p.id.is_empty() { "Voice".into() } else { p.id.clone() };
    }
    if !["builtin", "description", "clone"].contains(&p.mode.as_str()) {
        return Err("mode is builtin, description or clone".into());
    }
    if p.mode == "builtin" && !BUILTIN_VOICES.iter().any(|v| v.0 == p.voice) {
        return Err(format!("voice is one of {}", BUILTIN_VOICES.iter().map(|v| v.0).collect::<Vec<_>>().join(", ")));
    }
    p.description = short(&p.description, 300);
    if p.mode == "description" && p.description.is_empty() {
        return Err("describe the voice".into());
    }
    p.clone_file = short(&p.clone_file, 64);
    p.clone_text = short(&p.clone_text, 300);
    if p.mode == "clone" && p.clone_file.is_empty() {
        return Err("a recording of the voice is needed".into());
    }
    p.instruction = short(&p.instruction, 200);
    p.emotion = p.emotion.trim().to_lowercase();
    if !p.emotion.is_empty() && !EMOTIONS.iter().any(|e| e.0 == p.emotion) {
        return Err(format!("emotion is one of {}", EMOTIONS.iter().map(|e| e.0).collect::<Vec<_>>().join(", ")));
    }
    p.style = short(&p.style, 100);
    p.dialect = p.dialect.trim().to_lowercase();
    if !p.dialect.is_empty() && !DIALECTS.iter().any(|d| d.0 == p.dialect) {
        return Err("dialect is chuanyu or cantonese".into());
    }
    p.language = p.language.trim().to_lowercase();
    if !p.language.is_empty() && !LANGUAGES.contains(&p.language.as_str()) {
        return Err(format!("language is one of {}", LANGUAGES.join(", ")));
    }
    if !p.speed.is_finite() {
        p.speed = 1.0;
    }
    p.speed = p.speed.clamp(0.5, 2.0);
    p.pitch = p.pitch.clamp(-1, 1);
    p.volume = p.volume.clamp(-1, 1);
    p.allowed_tags = p.allowed_tags.iter().map(|t| short(t, 24)).filter(|t| !t.is_empty() && t.chars().all(|c| c.is_alphanumeric() || c == '_')).take(16).collect();
    p.test_line = short(&p.test_line, 200);
    if p.test_line.is_empty() {
        p.test_line = Preset::default().test_line;
    }
    p.kokoro_voice = p.kokoro_voice.clamp(0, crate::voicebot::VOICES.len() as i64 - 1);
    if p.mode == "clone" {
        // a cloned voice is never offered to kids
        p.kid_safe = false;
    }
    Ok(p)
}

/// Take out inline tags ([Laughter]) the preset doesn't allow.
pub fn strip_tags(text: &str, allowed: &[String]) -> String {
    let re = regex::Regex::new(r"\[([A-Za-z_][A-Za-z0-9_ ]{0,23})\]").unwrap();
    let out = re.replace_all(text, |c: &regex::Captures| {
        let t = c.get(1).unwrap().as_str();
        if allowed.iter().any(|a| a.eq_ignore_ascii_case(t)) {
            c.get(0).unwrap().as_str().to_string()
        } else {
            String::new()
        }
    });
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn level(n: i64, words: [&str; 3]) -> String {
    words[(n.clamp(-1, 1) + 1) as usize].to_string()
}

/// The Ming worker request for this preset and text (one task: the strongest control wins:
/// a clone, a built-in voice, a description, an instruction, an emotion, a dialect, then
/// speed / pitch / volume). `clone_path`: the clone recording on disk.
pub fn ming_request(p: &Preset, text: &str, clone_path: Option<&str>) -> Value {
    let mut r = json!({ "text": strip_tags(text, &p.allowed_tags) });
    let speed_word = if p.speed < 0.85 {
        -1
    } else if p.speed > 1.15 {
        1
    } else {
        0
    };
    let emotion = EMOTIONS.iter().find(|e| e.0 == p.emotion && e.0 != "neutral").map(|e| e.1);
    if p.mode == "clone" {
        r["task"] = json!("TTS");
        if let Some(path) = clone_path {
            r["prompt_wav_path"] = json!([path]);
            if !p.clone_text.is_empty() {
                r["prompt_text"] = json!(p.clone_text);
            }
        }
    } else if p.mode == "builtin" {
        r["task"] = json!("IP");
        r["ip"] = json!(p.voice);
    } else if p.mode == "description" {
        r["task"] = json!("VOICE_DESIGN");
        let mut d = p.description.clone();
        if !p.instruction.is_empty() {
            d = format!("{d} {}", p.instruction);
        }
        r["style"] = json!(d);
    }
    if r.get("task").is_none() {
        if !p.instruction.is_empty() {
            r["task"] = json!("FREEFORM");
            r["instruction"] = json!(p.instruction);
        } else if let Some(e) = emotion {
            r["task"] = json!("EMOTION");
            r["emotion"] = json!(e);
        } else if let Some(d) = DIALECTS.iter().find(|d| d.0 == p.dialect) {
            r["task"] = json!("DIALECT");
            r["dialect"] = json!(d.1);
        } else if speed_word != 0 || p.pitch != 0 || p.volume != 0 {
            r["task"] = json!("BASIC");
            r["speed"] = json!(level(speed_word, ["慢速", "中速", "快速"]));
            r["pitch"] = json!(level(p.pitch, ["低", "中", "高"]));
            r["volume"] = json!(level(p.volume, ["低", "中", "高"]));
        } else {
            r["task"] = json!("TTS");
        }
    }
    if !p.language.is_empty() && p.language != "zh" {
        r["language_id"] = json!(p.language);
    }
    r
}

/// A short fingerprint of what the voice sounds like (the clip cache's key with the text).
pub fn fingerprint(p: &Preset) -> String {
    use sha2::{Digest, Sha256};
    let mut q = p.clone();
    q.id.clear();
    q.name.clear();
    q.test_line.clear();
    hex::encode(&Sha256::digest(serde_json::to_vec(&q).unwrap_or_default())[..12])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid_and_kid_safe() {
        let d = defaults();
        assert_eq!(d.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), vec!["narrator", "announcer", "calm", "storyteller", "robot"]);
        for p in d {
            assert!(p.kid_safe);
            assert_eq!(clean(&serde_json::to_value(&p).unwrap()).unwrap(), p, "{}", p.id);
        }
    }

    #[test]
    fn requests_per_mode() {
        let b = default_by_id("narrator").unwrap();
        let r = ming_request(&b, "Hi [Laughter] there", None);
        assert_eq!(r["task"], "IP");
        assert_eq!(r["ip"], "UK_George");
        assert_eq!(r["text"], "Hi there", "tags not allowed are taken out");
        let a = default_by_id("announcer").unwrap();
        assert_eq!(ming_request(&a, "Go", None)["task"], "VOICE_DESIGN");
        let mut e = Preset { mode: "clone".into(), clone_file: "f1".into(), clone_text: "hello there".into(), ..Default::default() };
        let r = ming_request(&e, "x", Some("/v/f1.wav"));
        assert_eq!(r["task"], "TTS");
        assert_eq!(r["prompt_wav_path"], json!(["/v/f1.wav"]));
        assert_eq!(r["prompt_text"], "hello there");
        // no voice of its own: emotion, then dialect, then speed/pitch/volume
        e.mode = "x".into();
        e.emotion = "happy".into();
        assert_eq!(ming_request(&e, "x", None)["emotion"], "高兴");
        e.emotion.clear();
        e.dialect = "cantonese".into();
        assert_eq!(ming_request(&e, "x", None)["task"], "DIALECT");
        e.dialect.clear();
        e.speed = 1.5;
        e.pitch = -1;
        let r = ming_request(&e, "x", None);
        assert_eq!((r["task"].as_str(), r["speed"].as_str(), r["pitch"].as_str(), r["volume"].as_str()), (Some("BASIC"), Some("快速"), Some("低"), Some("中")));
        e.language = "fr".into();
        assert_eq!(ming_request(&e, "x", None)["language_id"], "fr");
        let mut t = b.clone();
        t.allowed_tags = vec!["laughter".into()];
        assert_eq!(ming_request(&t, "Hi [Laughter] there", None)["text"], "Hi [Laughter] there");
    }

    #[test]
    fn clean_rejects_and_caps() {
        assert!(clean(&json!({"mode": "builtin", "voice": "Nobody"})).is_err());
        assert!(clean(&json!({"mode": "description"})).is_err());
        assert!(clean(&json!({"mode": "clone"})).is_err());
        assert!(clean(&json!({"mode": "builtin", "emotion": "smug"})).is_err());
        let p = clean(&json!({"mode": "clone", "clone_file": "abc", "kid_safe": true, "speed": 9, "name": "x".repeat(200)})).unwrap();
        assert!(!p.kid_safe, "a cloned voice is never kid-safe");
        assert_eq!(p.speed, 2.0);
        assert_eq!(p.name.len(), 60);
    }

    #[test]
    fn fingerprint_ignores_names() {
        let a = default_by_id("narrator").unwrap();
        let mut b = a.clone();
        b.name = "Other".into();
        b.id = "other".into();
        assert_eq!(fingerprint(&a), fingerprint(&b));
        b.voice = "US_Emma".into();
        assert_ne!(fingerprint(&a), fingerprint(&b));
    }
}
