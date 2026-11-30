//! This Llamble's identity: a key pair made on its first run and kept in its database.
//! The instance ID is a hash of the public key (SHA-256, written in base32: 52 characters),
//! so nobody can claim another instance's ID without that instance's secret key. Names are
//! only labels; by default it's the instance's address.
//!
//! It's what the Llamble account link (llamble.com) registers, and later what sister
//! instances and the stranger network check each other's signatures against.

use crate::state::Shared;
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::OnceCell;

pub struct Identity {
    /// 52 lowercase base32 characters: the SHA-256 of the public key
    pub id: String,
    /// the public key, base64
    pub public: String,
    secret: SigningKey,
}

impl Identity {
    /// A signature (base64) over `msg` with this instance's secret key.
    pub fn sign(&self, msg: &str) -> String {
        base64::engine::general_purpose::STANDARD.encode(self.secret.sign(msg.as_bytes()).to_bytes())
    }
}

static ME: OnceCell<Identity> = OnceCell::const_new();

/// The ID for a public key: base32 (RFC 4648, lowercase, no padding) of its SHA-256.
pub fn id_for(public: &[u8; 32]) -> String {
    base32(&Sha256::digest(public))
}

fn base32(b: &[u8]) -> String {
    const A: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut out = String::new();
    let (mut buf, mut bits) = (0u32, 0u32);
    for &x in b {
        buf = (buf << 8) | x as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(A[((buf >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(A[((buf << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// This instance's identity (made and saved the first time it's asked for).
pub async fn get(state: &Shared) -> &'static Identity {
    ME.get_or_init(|| async {
        let saved: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = 'instance.identity'").fetch_optional(&state.db).await.ok().flatten();
        let secret = saved
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|v| v["secret"].as_str().and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok()))
            .and_then(|b| <[u8; 32]>::try_from(b).ok())
            .map(|b| SigningKey::from_bytes(&b));
        let secret = match secret {
            Some(k) => k,
            None => {
                let k = SigningKey::from_bytes(&rand::random::<[u8; 32]>());
                let v = json!({ "secret": base64::engine::general_purpose::STANDARD.encode(k.to_bytes()) });
                if let Err(e) = sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES ('instance.identity', ?)").bind(v.to_string()).execute(&state.db).await {
                    tracing::error!("couldn't save this Llamble's identity: {e}");
                }
                k
            }
        };
        let public = secret.verifying_key().to_bytes();
        Identity { id: id_for(&public), public: base64::engine::general_purpose::STANDARD.encode(public), secret }
    })
    .await
}

/// The default name: the address without the scheme ("chat.example.org").
pub fn default_name(address: &str) -> String {
    address.trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/').to_string()
}

/// GET /api/instance: who this Llamble is (public; other instances and llamble.com check
/// its signatures against this key).
pub async fn info(axum::extract::State(state): axum::extract::State<Shared>) -> axum::Json<Value> {
    let me = get(&state).await;
    axum::Json(json!({ "id": me.id, "key": me.public, "protocol": "llamble-identity/1" }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base32_matches_rfc4648() {
        assert_eq!(base32(b""), "");
        assert_eq!(base32(b"f"), "my");
        assert_eq!(base32(b"foobar"), "mzxw6ytboi");
        assert_eq!(id_for(&[0u8; 32]).len(), 52);
    }
}
