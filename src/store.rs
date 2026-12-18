use crate::{
    keys::Keys,
    model::{Batch, Envelope, GENESIS, Receipt},
};
use sqlx::{FromRow, PgPool, Postgres, Transaction, types::Json};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Invalid,
    Conflict,
    Busy,
    Corrupt,
    Storage,
    Retry,
}

impl From<sqlx::Error> for Failure {
    fn from(e: sqlx::Error) -> Self {
        use sqlx::Error;
        match e {
            Error::Database(d) => match d.code().as_deref() {
                Some("40001" | "40P01") => Self::Retry,
                Some("55P03" | "57014" | "53300" | "57P01") => Self::Busy,
                Some("23505") if d.constraint() == Some("audit_ids_pkey") => Self::Conflict,
                _ => Self::Storage,
            },
            Error::Io(_) | Error::PoolTimedOut | Error::PoolClosed => Self::Busy,
            _ => Self::Storage,
        }
    }
}

#[derive(FromRow)]
pub(crate) struct Row {
    pub tenant: Uuid,
    pub seq: i64,
    batch_id: Uuid,
    accepted_ms: i64,
    key_id: i32,
    pub previous: Vec<u8>,
    pub tag: Vec<u8>,
    pub payload: Json<Batch>,
}

impl Row {
    pub fn receipt(&self) -> Receipt {
        Receipt {
            tenant: self.tenant,
            seq: self.seq,
            batch_id: self.batch_id,
            accepted_ms: self.accepted_ms,
            key_id: self.key_id,
            previous: hex::encode(&self.previous),
            tag: hex::encode(&self.tag),
        }
    }
    pub fn verify(&self, keys: &Keys, tenant: Uuid) -> Result<(), Failure> {
        if self.tenant != tenant
            || self.payload.batch_id != self.batch_id
            || !self.payload.valid()
            || self.accepted_ms <= 0
            || self.seq <= 0
        {
            return Err(Failure::Corrupt);
        }
        if !self.matches(keys, &self.payload)? {
            return Err(Failure::Corrupt);
        }
        Ok(())
    }
    fn matches(&self, keys: &Keys, batch: &Batch) -> Result<bool, Failure> {
        let key = keys.get(self.key_id).ok_or(Failure::Corrupt)?;
        let previous = self
            .previous
            .as_slice()
            .try_into()
            .map_err(|_| Failure::Corrupt)?;
        Ok(Envelope {
            tenant: self.tenant,
            seq: self.seq,
            accepted_ms: self.accepted_ms,
            key_id: self.key_id,
            previous,
            batch,
        }
        .verify(key, &self.tag))
    }
}

pub(crate) async fn scope(tx: &mut Transaction<'_, Postgres>, tenant: Uuid) -> Result<(), Failure> {
    sqlx::query("SELECT set_config('audit.tenant',$1,true)")
        .bind(tenant.to_string())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub struct Saved {
    pub receipt: Receipt,
    pub fresh: bool,
}

pub async fn append(
    pool: &PgPool,
    keys: &Keys,
    tenant: Uuid,
    batch: &Batch,
) -> Result<Saved, Failure> {
    if !batch.valid() {
        return Err(Failure::Invalid);
    }
    for attempt in 0..3 {
        match write_once(pool, keys, tenant, batch).await {
            Err(Failure::Retry) if attempt < 2 => {
                let jitter = u64::from(Uuid::new_v4().as_bytes()[0]) % 16;
                tokio::time::sleep(std::time::Duration::from_millis((20 << attempt) + jitter))
                    .await;
            }
            Err(Failure::Retry) => return Err(Failure::Busy),
            other => return other,
        }
    }
    Err(Failure::Busy)
}

async fn write_once(
    pool: &PgPool,
    keys: &Keys,
    tenant: Uuid,
    batch: &Batch,
) -> Result<Saved, Failure> {
    let mut tx = pool.begin().await?;
    scope(&mut tx, tenant).await?;
    sqlx::query("SET LOCAL synchronous_commit = on")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL lock_timeout = '750ms'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL statement_timeout = '2s'")
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO audit_heads (tenant, seq, tag) VALUES ($1,0,$2) ON CONFLICT DO NOTHING",
    )
    .bind(tenant)
    .bind(GENESIS.as_slice())
    .execute(&mut *tx)
    .await?;
    let (head, tag): (i64, Vec<u8>) =
        sqlx::query_as("SELECT seq,tag FROM audit_heads WHERE tenant=$1 FOR UPDATE")
            .bind(tenant)
            .fetch_one(&mut *tx)
            .await?;
    let previous: &[u8; 32] = tag.as_slice().try_into().map_err(|_| Failure::Corrupt)?;
    if head == 0 {
        if previous != &GENESIS {
            return Err(Failure::Corrupt);
        }
    } else {
        let last =
            sqlx::query_as::<_, Row>("SELECT * FROM audit_batches WHERE tenant=$1 AND seq=$2")
                .bind(tenant)
                .bind(head)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or(Failure::Corrupt)?;
        last.verify(keys, tenant)?;
        if last.tag != tag {
            return Err(Failure::Corrupt);
        }
    }
    if let Some(old) =
        sqlx::query_as::<_, Row>("SELECT * FROM audit_batches WHERE tenant=$1 AND batch_id=$2")
            .bind(tenant)
            .bind(batch.batch_id)
            .fetch_optional(&mut *tx)
            .await?
    {
        old.verify(keys, tenant)?;
        if old.seq > head {
            return Err(Failure::Corrupt);
        }
        if !old.matches(keys, batch)? {
            return Err(Failure::Conflict);
        }
        tx.commit().await?;
        return Ok(Saved {
            receipt: old.receipt(),
            fresh: false,
        });
    }
    let seq = head.checked_add(1).ok_or(Failure::Corrupt)?;
    let ms: i64 =
        sqlx::query_scalar("SELECT floor(extract(epoch from clock_timestamp())*1000)::bigint")
            .fetch_one(&mut *tx)
            .await?;
    let env = Envelope {
        tenant,
        seq,
        previous,
        accepted_ms: ms,
        batch,
        key_id: keys.active,
    };
    let signature = env.sign(keys.get(keys.active).ok_or(Failure::Corrupt)?);
    let row=sqlx::query_as::<_,Row>("INSERT INTO audit_batches
      (tenant,seq,batch_id,accepted_ms,key_id,previous,tag,payload) VALUES ($1,$2,$3,$4,$5,$6,$7,$8) RETURNING *")
        .bind(tenant).bind(seq).bind(batch.batch_id).bind(ms).bind(keys.active).bind(previous.as_slice())
        .bind(signature.as_slice()).bind(Json(batch)).fetch_one(&mut *tx).await?;
    let ids: Vec<Uuid> = batch.events.iter().map(|e| e.event_id).collect();
    sqlx::query("INSERT INTO audit_ids (tenant,seq,event_id) SELECT $1,$2,unnest($3::uuid[])")
        .bind(tenant)
        .bind(seq)
        .bind(ids)
        .execute(&mut *tx)
        .await?;
    let updated = sqlx::query("UPDATE audit_heads SET seq=$2,tag=$3 WHERE tenant=$1 AND seq=$4")
        .bind(tenant)
        .bind(seq)
        .bind(signature.as_slice())
        .bind(head)
        .execute(&mut *tx)
        .await?;
    if updated.rows_affected() != 1 {
        return Err(Failure::Corrupt);
    }
    tx.commit().await?;
    Ok(Saved {
        receipt: row.receipt(),
        fresh: true,
    })
}
