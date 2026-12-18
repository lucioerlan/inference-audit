//! Apply migrations/001_ledger.sql to an isolated disposable database first.
use inference_audit::{
    keys::Keys,
    model::Batch,
    store::{Failure, Saved, append},
    verify::audit,
};
use sqlx::PgPool;
use uuid::Uuid;

fn ring(active: i32) -> Keys {
    let document = serde_json::json!({"active":active,"signing":[
        {"id":1,"key_hex":"11".repeat(32)},{"id":2,"key_hex":"22".repeat(32)}],"producers":[]});
    Keys::parse(&serde_json::to_vec(&document).unwrap()).unwrap()
}

fn batch() -> Batch {
    let mut b: Batch = serde_json::from_str(include_str!("../examples/interrupted.json")).unwrap();
    b.batch_id = Uuid::new_v4();
    for e in &mut b.events {
        e.event_id = Uuid::new_v4();
    }
    b
}

async fn database() -> PgPool {
    PgPool::connect(&std::env::var("AUDIT_TEST_DATABASE_URL").expect("test database required"))
        .await
        .unwrap()
}

#[tokio::test]
#[ignore = "requires an isolated PostgreSQL database"]
async fn concurrent_replay_rotation_and_witness() {
    let pool = database().await;
    let (tenant, other) = (Uuid::new_v4(), Uuid::new_v4());
    let k = ring(1);
    let b = batch();
    let (a, z) = tokio::join!(append(&pool, &k, tenant, &b), append(&pool, &k, tenant, &b));
    let (a, z) = (a.unwrap(), z.unwrap());
    assert_ne!(a.fresh, z.fresh);
    assert_eq!(a.receipt, z.receipt);
    assert_eq!(a.receipt.seq, 1);
    let rotated = ring(2);
    assert_eq!(
        append(&pool, &rotated, tenant, &b).await.unwrap().receipt,
        a.receipt
    );
    let independent = append(&pool, &rotated, other, &b).await.unwrap();
    assert_eq!(independent.receipt.seq, 1);
    assert_ne!(a.receipt.tag, independent.receipt.tag);
    let mut change = b.clone();
    change.events.reverse();
    assert!(matches!(
        append(&pool, &rotated, tenant, &change).await,
        Err(Failure::Conflict)
    ));
    let mut colliding = batch();
    colliding.events[1].event_id = b.events[0].event_id;
    assert!(matches!(
        append(&pool, &rotated, tenant, &colliding).await,
        Err(Failure::Conflict)
    ));
    colliding.events[1].event_id = Uuid::new_v4();
    let second = append(&pool, &rotated, tenant, &colliding).await.unwrap();
    assert_eq!(second.receipt.seq, 2);
    assert_eq!(
        audit(&pool, &rotated, tenant, &a.receipt).await.unwrap(),
        second.receipt
    );
    let mut forged = second.receipt.clone();
    forged.key_id = 1;
    assert_eq!(
        audit(&pool, &rotated, tenant, &forged).await,
        Err(Failure::Corrupt)
    );
    forged.seq = 3;
    assert_eq!(
        audit(&pool, &rotated, tenant, &forged).await,
        Err(Failure::Corrupt)
    );
    assert_eq!(
        audit(&pool, &rotated, other, &a.receipt).await,
        Err(Failure::Invalid)
    );
}

#[tokio::test]
#[ignore = "requires an isolated PostgreSQL database"]
async fn event_collision_has_one_winner() {
    let pool = database().await;
    let tenant = Uuid::new_v4();
    let (a, mut b) = (batch(), batch());
    b.events[1].event_id = a.events[1].event_id;
    let keys = ring(1);
    let (l, r) = tokio::join!(
        append(&pool, &keys, tenant, &a),
        append(&pool, &keys, tenant, &b)
    );
    assert!(matches!(
        (l, r),
        (Ok(Saved { fresh: true, .. }), Err(Failure::Conflict))
            | (Err(Failure::Conflict), Ok(Saved { fresh: true, .. }))
    ));
}
