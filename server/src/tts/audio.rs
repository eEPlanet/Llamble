//! WAV handling for the speech engine: every clip leaves as 16-bit PCM mono (Ming writes
//! 32-bit float), and game clips are made small with Ogg Vorbis when ffmpeg is here.
use std::time::Duration;

/// (sample rate, channels, bits, float?, PCM bytes) of a RIFF/WAVE file.
fn parse(w: &[u8]) -> Option<(u32, u16, u16, bool, &[u8])> {
    if w.len() < 12 || &w[0..4] != b"RIFF" || &w[8..12] != b"WAVE" {
        return None;
    }
    let mut i = 12;
    let mut fmt: Option<(u16, u16, u32, u16)> = None;
    while i + 8 <= w.len() {
        let id = &w[i..i + 4];
        let len = u32::from_le_bytes([w[i + 4], w[i + 5], w[i + 6], w[i + 7]]) as usize;
        let body = i + 8;
        if id == b"fmt " && body + 16 <= w.len() {
            let tag = u16::from_le_bytes([w[body], w[body + 1]]);
            let ch = u16::from_le_bytes([w[body + 2], w[body + 3]]);
            let rate = u32::from_le_bytes([w[body + 4], w[body + 5], w[body + 6], w[body + 7]]);
            let bits = u16::from_le_bytes([w[body + 14], w[body + 15]]);
            fmt = Some((tag, ch, rate, bits));
        } else if id == b"data" {
            let (tag, ch, rate, bits) = fmt?;
            let end = (body + len).min(w.len());
            // 3 = IEEE float; 0xFFFE = extensible (assume float when 32 bits)
            let float = tag == 3 || (tag == 0xFFFE && bits == 32);
            return Some((rate, ch.max(1), bits, float, &w[body..end]));
        }
        i = body + len + (len & 1);
    }
    None
}

/// A 16-bit PCM WAV header and body.
pub fn wav16(pcm: &[u8], rate: u32) -> Vec<u8> {
    let mut w = Vec::with_capacity(44 + pcm.len());
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&(rate * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    w.extend_from_slice(pcm);
    w
}

/// Any WAV the engines write -> (16-bit PCM mono WAV, its length in ms).
pub fn normalize(w: &[u8]) -> Option<(Vec<u8>, i64)> {
    let (rate, ch, bits, float, data) = parse(w)?;
    if rate == 0 {
        return None;
    }
    let bps = (bits / 8) as usize;
    if bps == 0 {
        return None;
    }
    let frame = bps * ch as usize;
    let frames = data.len() / frame;
    let mut out = Vec::with_capacity(frames * 2);
    for f in 0..frames {
        // first channel
        let s = &data[f * frame..f * frame + bps];
        let v: i16 = match (float, bits) {
            (true, 32) => (f32::from_le_bytes([s[0], s[1], s[2], s[3]]).clamp(-1.0, 1.0) * 32767.0) as i16,
            (false, 16) => i16::from_le_bytes([s[0], s[1]]),
            (false, 24) => i16::from_le_bytes([s[1], s[2]]),
            (false, 32) => i16::from_le_bytes([s[2], s[3]]),
            (false, 8) => ((s[0] as i16) - 128) << 8,
            _ => return None,
        };
        out.extend_from_slice(&v.to_le_bytes());
    }
    let ms = frames as i64 * 1000 / rate as i64;
    Some((wav16(&out, rate), ms))
}

/// Length of a WAV (ms).
pub fn wav_ms(w: &[u8]) -> i64 {
    match parse(w) {
        Some((rate, ch, bits, _, data)) if rate > 0 && bits >= 8 => (data.len() as i64 / (bits as i64 / 8) / ch as i64) * 1000 / rate as i64,
        _ => 0,
    }
}

/// A game clip: Ogg Vorbis (small; Godot loads it) when ffmpeg can make one, else the WAV.
pub async fn for_games(wav: &[u8]) -> (Vec<u8>, &'static str) {
    let run = async {
        let mut c = tokio::process::Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-f", "wav", "-i", "pipe:0", "-ac", "1", "-ar", "24000", "-c:a", "libvorbis", "-q:a", "2", "-f", "ogg", "pipe:1"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .ok()?;
        let mut stdin = c.stdin.take()?;
        let data = wav.to_vec();
        let feed = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            let _ = stdin.write_all(&data).await;
        });
        let out = c.wait_with_output().await.ok()?;
        let _ = feed.await;
        (out.status.success() && out.stdout.len() > 32 && &out.stdout[0..4] == b"OggS").then_some(out.stdout)
    };
    match tokio::time::timeout(Duration::from_secs(20), run).await {
        Ok(Some(o)) => (o, "ogg"),
        _ => (wav.to_vec(), "wav"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn float_wav(samples: &[f32], rate: u32) -> Vec<u8> {
        let mut w = b"RIFF\0\0\0\0WAVE".to_vec();
        w.extend_from_slice(b"fmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&3u16.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&rate.to_le_bytes());
        w.extend_from_slice(&(rate * 4).to_le_bytes());
        w.extend_from_slice(&4u16.to_le_bytes());
        w.extend_from_slice(&32u16.to_le_bytes());
        // an extra chunk before the data, as Ming writes (fact, PEAK)
        w.extend_from_slice(b"fact");
        w.extend_from_slice(&4u32.to_le_bytes());
        w.extend_from_slice(&(samples.len() as u32).to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&((samples.len() * 4) as u32).to_le_bytes());
        for s in samples {
            w.extend_from_slice(&s.to_le_bytes());
        }
        w
    }

    #[test]
    fn float_to_pcm16() {
        let w = float_wav(&vec![0.5; 44100], 44100);
        assert_eq!(wav_ms(&w), 1000);
        let (n, ms) = normalize(&w).unwrap();
        assert_eq!(ms, 1000);
        assert_eq!(n.len(), 44 + 88200);
        assert_eq!(i16::from_le_bytes([n[44], n[45]]), 16383);
        assert_eq!(wav_ms(&n), 1000);
        // already 16-bit: the same
        let (m, ms2) = normalize(&n).unwrap();
        assert_eq!((m, ms2), (n, 1000));
        assert!(normalize(b"nope").is_none());
    }
}
