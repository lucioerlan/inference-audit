//! A snapshot scan with a witness chosen outside PostgreSQL.
use crate::{
    keys::Keys,
    model::{GENESIS, Receipt},
    store::{Failure, Row, scope},
};
use sqlx::PgPool;
use std::collections::HashMap;
use uuid::Uuid;

pub async fn audit(
    pool: &PgPool,
    keys: &Keys,
    tenant: Uuid,
    witness: &Receipt,
) -> Result<Receipt, Failure> {
    if witness.tenant != tenant || witness.seq < 1 {
        return Err(Failure::Invalid);
    }
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    scope(&mut tx, tenant).await?;
    let (head, tag): (i64, Vec<u8>) =
        sqlx::query_as("SELECT seq,tag FROM audit_heads WHERE tenant=$1")
            .bind(tenant)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(Failure::Corrupt)?;
    if head < witness.seq {
        return Err(Failure::Corrupt);
    }
    let mut cursor = 0i64;
    let mut previous = GENESIS.to_vec();
    let mut last = None;
    loop {
        let rows = sqlx::query_as::<_, Row>(
            "SELECT * FROM audit_batches WHERE tenant=$1 AND seq>$2 ORDER BY seq LIMIT 64",
        )
        .bind(tenant)
        .bind(cursor)
        .fetch_all(&mut *tx)
        .await?;
        let Some(end) = rows.last().map(|r| r.seq) else {
            break;
        };
        let indices: Vec<(Uuid, i64)> = sqlx::query_as(
            "SELECT event_id,seq FROM audit_ids WHERE tenant=$1 AND seq>$2 AND seq<=$3",
        )
        .bind(tenant)
        .bind(cursor)
        .bind(end)
        .fetch_all(&mut *tx)
        .await?;
        // Bound index work even if unexpected extra IDs were inserted outside the API.
        if indices.len() > rows.len() * crate::model::MAX_EVENTS {
            return Err(Failure::Corrupt);
        }
        let mut index: HashMap<Uuid, i64> = indices.into_iter().collect();
        for row in rows {
            row.verify(keys, tenant)?;
            if Some(row.seq) != cursor.checked_add(1) || row.previous != previous {
                return Err(Failure::Corrupt);
            }
            for e in &row.payload.events {
                if index.remove(&e.event_id) != Some(row.seq) {
                    return Err(Failure::Corrupt);
                }
            }
            let receipt = row.receipt();
            if row.seq == witness.seq && &receipt != witness {
                return Err(Failure::Corrupt);
            }
            cursor = row.seq;
            previous = row.tag;
            last = Some(receipt);
        }
        if !index.is_empty() {
            return Err(Failure::Corrupt);
        }
    }
    if cursor != head || tag != previous {
        return Err(Failure::Corrupt);
    }
    tx.commit().await?;
    last.ok_or(Failure::Corrupt)
}
