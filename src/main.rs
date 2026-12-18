use inference_audit::{
    keys::Keys,
    model::Receipt,
    service::{Service, app, management},
    verify::audit,
};
use sqlx::postgres::PgPoolOptions;
use std::{env, fs, process::ExitCode, time::Duration};
use tokio::net::TcpListener;

fn number(name: &str, default: usize) -> Result<usize, &'static str> {
    match env::var(name) {
        Ok(v) => v.parse().map_err(|_| "invalid limit"),
        Err(env::VarError::NotPresent) => Ok(default),
        Err(_) => Err("invalid configuration"),
    }
}

async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).expect("install signal handler");
        tokio::select! {
            _=term.recv()=>{},
            _=tokio::signal::ctrl_c()=>{},
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

async fn run() -> Result<(), &'static str> {
    let args: Vec<_> = env::args().skip(1).collect();
    let config = env::var("AUDIT_KEYS_FILE").map_err(|_| "missing key file path")?;
    let keys = Keys::parse(&fs::read(config).map_err(|_| "cannot read key file")?)
        .ok_or("invalid key configuration")?;
    let url = env::var("DATABASE_URL").map_err(|_| "missing database URL")?;
    let capacity = number("WRITERS", 16)?;
    if !(2..=256).contains(&capacity) {
        return Err("invalid writer limit");
    }
    let pool = PgPoolOptions::new()
        .max_connections((capacity + 1) as u32)
        .acquire_timeout(Duration::from_secs(2))
        .connect(&url)
        .await
        .map_err(|_| "database connection failed")?;

    match args.as_slice() {
        [mode, tenant, path] if mode == "verify" => {
            let tenant = tenant.parse().map_err(|_| "invalid tenant UUID")?;
            let receipt: Receipt =
                serde_json::from_slice(&fs::read(path).map_err(|_| "witness file unavailable")?)
                    .map_err(|_| "invalid witness JSON")?;
            let head = audit(&pool, &keys, tenant, &receipt)
                .await
                .map_err(|e| match e {
                    inference_audit::store::Failure::Corrupt => {
                        "integrity failure or missing historical key"
                    }
                    inference_audit::store::Failure::Invalid => "witness scope mismatch",
                    _ => "verification incomplete: storage error",
                })?;
            println!(
                "{}",
                serde_json::to_string(&head).map_err(|_| "encoding failed")?
            );
        }
        [mode] if mode == "serve" => {
            let state = Service::new(pool, keys, capacity, number("WRITERS_PER_TENANT", 4)?)?;
            let api = TcpListener::bind("0.0.0.0:8080")
                .await
                .map_err(|_| "cannot bind API")?;
            let admin = TcpListener::bind("0.0.0.0:9090")
                .await
                .map_err(|_| "cannot bind management")?;
            let ingest = axum::serve(api, app(state.clone())).with_graceful_shutdown(shutdown());
            let health = axum::serve(admin, management(state)).with_graceful_shutdown(shutdown());
            tokio::try_join!(async { ingest.await }, async { health.await })
                .map_err(|_| "listener failed")?;
        }
        _ => return Err("usage: inference-audit serve | verify TENANT_UUID RECEIPT_FILE"),
    }
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::FAILURE
        }
    }
}
