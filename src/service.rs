use crate::{
    keys::Keys,
    model::{Batch, MAX_BODY},
    store::{Failure, append},
};
use axum::{
    Json, Router,
    body::to_bytes,
    extract::{Request, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use prometheus::{
    Encoder, Histogram, HistogramOpts, IntCounter, IntCounterVec, Opts, Registry, TextEncoder,
};
use sqlx::PgPool;
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::{sync::Semaphore, time::timeout};
use uuid::Uuid;

pub struct Service {
    pool: PgPool,
    keys: Keys,
    global: Semaphore,
    tenants: HashMap<Uuid, Semaphore>,
    metrics: Registry,
    requests: IntCounterVec,
    events: IntCounter,
    tokens: IntCounter,
    latency: Histogram,
    capacity: usize,
}

impl Service {
    pub fn new(
        pool: PgPool,
        keys: Keys,
        capacity: usize,
        per_tenant: usize,
    ) -> Result<Arc<Self>, &'static str> {
        if !(2..=256).contains(&capacity) || per_tenant == 0 || per_tenant >= capacity {
            return Err("invalid concurrency limits");
        }
        let tenants: HashMap<_, _> = keys
            .tenants()
            .map(|t| (t, Semaphore::new(per_tenant)))
            .collect();
        if tenants.is_empty() {
            return Err("no producer configured");
        }
        let metrics = Registry::new();
        let requests = IntCounterVec::new(
            Opts::new("audit_requests_total", "Batch requests by HTTP status"),
            &["code"],
        )
        .unwrap();
        let events =
            IntCounter::new("audit_events_total", "Events in observed fresh commits").unwrap();
        let tokens = IntCounter::new(
            "audit_tokens_total",
            "Reported input plus output tokens in observed fresh commits",
        )
        .unwrap();
        let latency = Histogram::with_opts(
            HistogramOpts::new("audit_request_seconds", "Time to a batch response")
                .buckets(vec![0.01, 0.05, 0.1, 0.25, 0.5, 1., 2., 4., 8.]),
        )
        .unwrap();
        metrics.register(Box::new(requests.clone())).unwrap();
        metrics.register(Box::new(events.clone())).unwrap();
        metrics.register(Box::new(tokens.clone())).unwrap();
        metrics.register(Box::new(latency.clone())).unwrap();
        Ok(Arc::new(Self {
            pool,
            keys,
            global: Semaphore::new(capacity),
            tenants,
            capacity,
            metrics,
            requests,
            events,
            tokens,
            latency,
        }))
    }
}

pub fn app(state: Arc<Service>) -> Router {
    Router::new()
        .route("/v1/batches", post(ingest))
        .with_state(state)
}

pub fn management(state: Arc<Service>) -> Router {
    Router::new()
        .route("/live", get(|| async { StatusCode::NO_CONTENT }))
        .route("/ready", get(ready))
        .route("/metrics", get(metrics))
        .with_state(state)
}

async fn ready(State(s): State<Arc<Service>>) -> StatusCode {
    let check=sqlx::query("SELECT h.seq,b.batch_id,i.event_id FROM audit_heads h, audit_batches b, audit_ids i LIMIT 0").execute(&s.pool);
    match timeout(Duration::from_secs(1), check).await {
        Ok(Ok(_)) => StatusCode::NO_CONTENT,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    }
}

async fn metrics(State(s): State<Arc<Service>>) -> Response {
    let encoder = TextEncoder::new();
    let mut out = Vec::new();
    if encoder.encode(&s.metrics.gather(), &mut out).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let active = s.capacity - s.global.available_permits();
    out.extend_from_slice(
        format!("# TYPE audit_inflight gauge\naudit_inflight {active}\n").as_bytes(),
    );
    (
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        out,
    )
        .into_response()
}

async fn ingest(State(s): State<Arc<Service>>, request: Request) -> Response {
    let _timer = s.latency.start_timer();
    let result = timeout(Duration::from_secs(8), process(&s, request)).await;
    let response = match result {
        Err(_) | Ok(Err(StatusCode::SERVICE_UNAVAILABLE)) => (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::RETRY_AFTER, "1")],
        )
            .into_response(),
        Ok(Err(status)) => status.into_response(),
        Ok(Ok(response)) => response,
    };
    s.requests
        .with_label_values(&[response.status().as_str()])
        .inc();
    response
}

async fn process(s: &Service, request: Request) -> Result<Response, StatusCode> {
    let headers = request.headers();
    let mut auth = headers.get_all(header::AUTHORIZATION).iter();
    let tenant = auth
        .next()
        .and_then(|h| h.to_str().ok())
        .and_then(|h| s.keys.authenticate(h))
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if auth.next().is_some() {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if !headers
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"))
    {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let _tenant = s
        .tenants
        .get(&tenant)
        .ok_or(StatusCode::UNAUTHORIZED)?
        .try_acquire()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let _global = s
        .global
        .try_acquire()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let raw = to_bytes(request.into_body(), MAX_BODY)
        .await
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    let batch: Batch = serde_json::from_slice(&raw).map_err(|_| StatusCode::BAD_REQUEST)?;
    let saved = append(&s.pool, &s.keys, tenant, &batch)
        .await
        .map_err(|e| match e {
            Failure::Invalid => StatusCode::BAD_REQUEST,
            Failure::Busy | Failure::Retry => StatusCode::SERVICE_UNAVAILABLE,
            Failure::Conflict => StatusCode::CONFLICT,
            Failure::Corrupt | Failure::Storage => StatusCode::INTERNAL_SERVER_ERROR,
        })?;
    let status = if saved.fresh {
        s.tokens.inc_by(batch.tokens());
        s.events.inc_by(batch.events.len() as u64);
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(saved.receipt)).into_response())
}
