use inference_audit::keys::Keys;
use inference_audit::model::{Batch, Envelope, GENESIS, MAX_EVENTS};
use uuid::Uuid;
const EXAMPLE: &str = include_str!("../examples/interrupted.json");

#[test]
fn allowlist_is_closed_at_both_levels() {
    assert!(serde_json::from_str::<Batch>(&EXAMPLE.replacen('{', "{\"tenant\":0,", 1)).is_err());
    assert!(
        serde_json::from_str::<Batch>(
            &EXAMPLE.replace("\"route\"", "\"prompt\":\"sensitive\",\"route\"")
        )
        .is_err()
    );
    let mut b: Batch = serde_json::from_str(EXAMPLE).unwrap();
    assert!(b.valid());
    b.events[1].latency_ms = 86_400_001;
    assert!(!b.valid());
    b.events[1] = b.events[0].clone();
    assert!(!b.valid());
    b.events.clear();
    assert!(!b.valid());
    let mut b: Batch = serde_json::from_str(EXAMPLE).unwrap();
    let sample = b.events[0].clone();
    while b.events.len() <= MAX_EVENTS {
        let mut e = sample.clone();
        e.event_id = Uuid::new_v4();
        b.events.push(e);
    }
    assert!(!b.valid());
}

#[test]
fn tags_bind_position_tenant_content_and_order() {
    let mut b: Batch = serde_json::from_str(EXAMPLE).unwrap();
    let tenant = Uuid::new_v4();
    let key = [9; 32];
    let env = Envelope {
        tenant,
        seq: 1,
        accepted_ms: 7,
        previous: &GENESIS,
        key_id: 1,
        batch: &b,
    };
    let tag = env.sign(&key);
    assert!(env.verify(&key, &tag));
    assert!(!env.verify(&[8; 32], &tag));
    assert!(!Envelope { seq: 2, ..env }.verify(&key, &tag));
    assert!(
        !Envelope {
            tenant: Uuid::new_v4(),
            ..env
        }
        .verify(&key, &tag)
    );
    assert!(
        !Envelope {
            previous: &[8; 32],
            ..env
        }
        .verify(&key, &tag)
    );
    let old = b.clone();
    b.events.reverse();
    let env = Envelope {
        tenant,
        seq: 1,
        accepted_ms: 7,
        previous: &GENESIS,
        key_id: 1,
        batch: &b,
    };
    assert!(!env.verify(&key, &tag));
    let mut modified = old;
    modified.events[1].output_tokens += 1;
    assert!(
        !Envelope {
            batch: &modified,
            ..env
        }
        .verify(&key, &tag)
    );
}

#[test]
fn reject_ambiguous_credentials() {
    let producer = serde_json::json!({"tenant":Uuid::new_v4(),"token_sha256":"01".repeat(32)});
    let doc = serde_json::json!({"active":1,"signing":[{"id":1,"key_hex":"23".repeat(32)}],"producers":[producer,producer]});
    assert!(Keys::parse(&serde_json::to_vec(&doc).unwrap()).is_none());
}
