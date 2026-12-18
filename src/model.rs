use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::HashSet;
use uuid::{Uuid, Variant, Version};

pub const MAX_EVENTS: usize = 128;
pub const MAX_BODY: usize = 65_536;
pub const GENESIS: [u8; 32] = [0; 32];

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum Route {
    Chat = 1,
    Embedding = 2,
    Rerank = 3,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum Outcome {
    Completed = 1,
    Cancelled = 2,
    Interrupted = 3,
    Denied = 4,
    Failed = 5,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub event_id: Uuid,
    pub route: Route,
    pub outcome: Outcome,
    pub latency_ms: u32,
    pub input_tokens: u32,
    pub output_tokens: u32,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    pub batch_id: Uuid,
    pub events: Vec<Event>,
}

impl Batch {
    pub fn valid(&self) -> bool {
        fn random_id(id: Uuid) -> bool {
            id.get_variant() == Variant::RFC4122 && id.get_version() == Some(Version::Random)
        }
        let mut ids = HashSet::new();
        random_id(self.batch_id)
            && (1..=MAX_EVENTS).contains(&self.events.len())
            && self.events.iter().all(|e| {
                random_id(e.event_id)
                    && ids.insert(e.event_id)
                    && e.latency_ms <= 86_400_000
                    && e.input_tokens <= 100_000_000
                    && e.output_tokens <= 100_000_000
            })
    }

    pub fn tokens(&self) -> u64 {
        self.events
            .iter()
            .map(|e| u64::from(e.input_tokens) + u64::from(e.output_tokens))
            .sum()
    }
}

/// A witness can store the returned JSON verbatim. Tags are lowercase hex.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub tenant: Uuid,
    pub seq: i64,
    pub batch_id: Uuid,
    pub accepted_ms: i64,
    pub key_id: i32,
    pub previous: String,
    pub tag: String,
}

/// Fixed-width encoding avoids reliance on the order of keys in JSONB.
pub struct Envelope<'a> {
    pub tenant: Uuid,
    pub seq: i64,
    pub accepted_ms: i64,
    pub previous: &'a [u8; 32],
    pub key_id: i32,
    pub batch: &'a Batch,
}

impl Envelope<'_> {
    fn mac(&self, key: &[u8; 32]) -> Hmac<Sha256> {
        let mut h = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts 32-byte keys");
        h.update(b"inference-audit/v1\0");
        h.update(self.tenant.as_bytes());
        h.update(&self.seq.to_be_bytes());
        h.update(&self.accepted_ms.to_be_bytes());
        h.update(&self.key_id.to_be_bytes());
        h.update(self.previous);
        h.update(self.batch.batch_id.as_bytes());
        h.update(&(self.batch.events.len() as u32).to_be_bytes());
        for e in &self.batch.events {
            h.update(e.event_id.as_bytes());
            h.update(&[e.route as u8, e.outcome as u8]);
            h.update(&e.latency_ms.to_be_bytes());
            h.update(&e.input_tokens.to_be_bytes());
            h.update(&e.output_tokens.to_be_bytes());
        }
        h
    }

    pub fn sign(&self, key: &[u8; 32]) -> [u8; 32] {
        self.mac(key).finalize().into_bytes().into()
    }

    pub fn verify(&self, key: &[u8; 32], tag: &[u8]) -> bool {
        self.mac(key).verify_slice(tag).is_ok()
    }
}
