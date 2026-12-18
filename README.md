# Inference Audit

A small Rust service for recording the outcome of model requests without storing prompts, completions or tool arguments.

A streaming request returns HTTP 200. The provider drops the connection after 18 tokens. The gateway retries and the second attempt completes. Both attempts consumed capacity. An incident reviewer should be able to distinguish them, check their order within the submitted batch and establish whether the original record still exists.

[Read the two-event example](examples/interrupted.json) · [Behavioral contract](docs/specs/001-batch-ledger.md) · [Storage design](docs/design.md) · [Operator guide](docs/operations.md)

## Where the receipt goes

```mermaid
sequenceDiagram
    participant G as Gateway outbox
    participant A as Audit API
    participant DB as PostgreSQL
    participant W as Independent witness
    participant V as Offline verifier
    G->>A: Two completed attempt records with stable IDs
    A->>DB: Lock tenant head and validate prior tag
    A->>DB: Append batch, reserve both IDs, advance head
    DB-->>A: Commit
    A-->>G: Receipt for sequence n
    G->>W: Retain highest observed receipt
    W->>V: Trusted receipt for tenant and sequence
    V->>DB: Read one consistent snapshot
    V-->>V: Check each link, event index and witness
```

This repository provides the ingestion API, schema, verifier, container and Helm chart. The producer outbox and independent witness are integration boundaries. The walkthrough uses local files to illustrate both.

## Record a batch

Requirements include Docker Compose, Python 3 and curl on Linux. Run the commands from the repository root as an ordinary user. Initialization writes disposable credentials to an ignored directory and refuses to replace an existing directory.

```sh
python3 examples/init.py
docker compose --env-file .local/compose.env up --build -d
curl --retry 10 --retry-connrefused --retry-delay 2 -fsS http://localhost:9090/ready
curl -fsS -H @.local/auth -H 'Content-Type: application/json' \
  --data-binary @examples/interrupted.json \
  http://localhost:8080/v1/batches -o .local/receipt.json
cat .local/receipt.json
```

A first submission returns 201. If a response is lost, resend the same batch. A duplicate returns 200 and the original receipt. Changing the event order under the same batch ID returns 409. Generate fresh event IDs for a second inference attempt, even if the application used the same prompt.

## Verify what the gateway received

```sh
docker compose --env-file .local/compose.env run --rm --no-deps \
  -v "$PWD/.local/receipt.json:/witness.json:ro" \
  audit verify "$(cat .local/tenant)" /witness.json
```

The verifier prints the current head receipt on success. An older receipt remains valid when the chain grows. A head behind the witness, a missing history key or an inconsistent event index stops verification. Keep the trusted receipt separately from the database and its backups. A valid chain alone cannot show whether a suffix was deleted.

## Producer contract

Send a bearer token and JSON to `POST /v1/batches`. Resolve the tenant through the token mapping. Each batch contains 1–128 events and fits within 64 KiB. Unknown fields fail validation. See [the Rust types](src/model.rs) for numeric bounds.

| Field | Accepted values |
| --- | --- |
| `batch_id`, `event_id` | Random UUIDv4 values, unique within a tenant |
| `route` | `chat`, `embedding`, `rerank` |
| `outcome` | `completed`, `interrupted`, `cancelled`, `denied`, `failed` |
| `latency_ms` | Integer from 0 through 86,400,000 |
| `input_tokens`, `output_tokens` | Integers from 0 through 100,000,000 each |

Treat 400, 401, 413 and 415 as producer errors. Investigate 409 as an identity collision. Back off with jitter on 503 and respect `Retry-After`. Preserve the outbox entry on a timeout or 500 until the outcome is known. Never log raw requests when diagnosing rejection.

## Deployment and checks

The [Helm chart](chart/) targets an existing PostgreSQL service. Start with the [capacity model and key rotation procedure](docs/operations.md). Build and publish your own image before installing the chart.

Run the following checks in a Rust 1.93 environment. The database tests need a separate disposable database with the [migration](migrations/001_ledger.sql) applied. They leave records behind. The local Compose database has no published host port.

```sh
cargo fmt --check
cargo test --locked
AUDIT_TEST_DATABASE_URL="$DISPOSABLE_DATABASE_URL" cargo test --locked --test transactions -- --ignored
helm template review chart --set autoscaling.enabled=true
```

These commands describe the validation procedure. No benchmark, deployment or runtime pass is claimed.
