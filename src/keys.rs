use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use uuid::Uuid;

type Key = [u8; 32];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    active: i32,
    signing: Vec<SigningKey>,
    producers: Vec<Producer>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SigningKey {
    id: i32,
    key_hex: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Producer {
    tenant: Uuid,
    token_sha256: String,
}

/// Omit Debug and Serialize to reduce accidental disclosure.
pub struct Keys {
    pub active: i32,
    signing: HashMap<i32, Key>,
    producers: HashMap<Key, Uuid>,
}

impl Keys {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let config: Document = serde_json::from_slice(bytes).ok()?;
        let mut keys = Self {
            active: config.active,
            signing: HashMap::new(),
            producers: HashMap::new(),
        };
        for s in config.signing {
            let key: Key = hex::decode(s.key_hex).ok()?.try_into().ok()?;
            if s.id <= 0 || key == [0; 32] || keys.signing.insert(s.id, key).is_some() {
                return None;
            }
        }
        for p in config.producers {
            let digest: Key = hex::decode(p.token_sha256).ok()?.try_into().ok()?;
            if p.tenant.is_nil() || keys.producers.insert(digest, p.tenant).is_some() {
                return None;
            }
        }
        keys.signing.get(&keys.active)?;
        Some(keys)
    }
    pub fn get(&self, key_id: i32) -> Option<&Key> {
        self.signing.get(&key_id)
    }
    pub fn tenants(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.producers.values().copied()
    }
    pub fn authenticate(&self, value: &str) -> Option<Uuid> {
        let token = value.strip_prefix("Bearer ")?;
        if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let digest: Key = Sha256::digest(token.as_bytes()).into();
        self.producers.get(&digest).copied()
    }
}
