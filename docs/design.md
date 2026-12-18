# Receipt design

## Three identifiers and two notions of order

A tenant is a credential binding. An event ID identifies one attempt to invoke a model. A batch ID identifies a producer retry unit. Keeping the latter two distinct lets a gateway retry delivery without losing the cost of a failed model attempt.

The primary key of `audit_batches` is the pair of tenant and sequence. Sequence orders committed batches within that tenant. A producer can submit an earlier attempt late. The receipt time is the database clock at insertion, so event order across producers cannot be inferred from it. Array order within a batch is authenticated.

## Transaction boundary

1. Set the tenant on the transaction with `set_config(..., true)`. Policies constrain all three tables. Every query also scopes reads explicitly.
2. Insert a zero head on first write. Lock that tenant's head with `FOR UPDATE`. Different tenants use different rows.
3. Authenticate the head batch. Look up the supplied batch ID. For a replay, validate the stored payload and re-evaluate the receipt using the incoming typed batch and the historical key. A valid match yields the original receipt.
4. For a new batch, authenticate the envelope, insert the JSONB row and expand event UUIDs into a unique tenant index. A conflicting event aborts the whole transaction.
5. Advance the head, require one updated row and acknowledge after commit. PostgreSQL synchronous commit is enabled for the transaction. Failover durability still depends on the database replication configuration.

The writer retries SQLSTATE 40001 and 40P01 at most twice with exponential delay and jitter. A dropped connection during commit is ambiguous, so the caller owns that retry. Reusing the batch ID makes ambiguity recoverable.

## Version one tag

The tag is HMAC-SHA256 from the RustCrypto implementation. The input format is independent of JSON object ordering, whitespace and UUID text spelling. Integers use big-endian order. UUIDs are 16 bytes in network order.

| Position | Bytes |
| --- | --- |
| Domain separator | ASCII `inference-audit/v1` followed by one zero byte |
| Tenant, sequence, acceptance milliseconds, key ID | UUID, i64, i64, i32 |
| Parent | 32 raw bytes, all zero at genesis |
| Batch ID, event count | UUID, u32 |
| Repeated in supplied order | Event UUID, route u8, outcome u8, latency u32, input u32, output u32 |

Route tags are 1 for chat, 2 for embedding and 3 for rerank. The outcome tags are 1 for completed, 2 for cancelled, 3 for interrupted, 4 for denied and 5 for failed. Never recycle a numeric tag. A change to that layout requires a new domain separator and a reader for old records.

The key ID lives on each row. During rotation a replay can still match its original receipt. A writer also needs the prior head key before it can extend a tenant's history.

## Witnesses and trust

A gateway puts the highest receipt it has observed into a separately administered store. In concurrent delivery, update that record only when the new sequence is greater. A different tag at the same sequence merits investigation. If the witness write fails, keep the original batch in a durable producer outbox and retry both steps.

Verification scans pages of 64 batches within one repeatable-read, read-only transaction. Each page reconciles the event-ID index with the payloads. The algorithm checks contiguous sequence numbers from one, parent links, authenticated data, the exact witness at its claimed sequence and the final database head. A complete scan is linear in the number of records. An active snapshot can delay vacuum, so schedule and monitor long scans.

A database operator without the signing keys cannot produce a valid tag for modified payloads. A compromised API or verifier has symmetric key material. A valid receipt provides no independent proof of the truth of input values. Maintain a separate custody policy for keys and checkpoints.

## Privacy and isolation

There is no free-form prompt, user identifier, URL or tool argument in the accepted schema. UUIDs remain correlatable metadata. Require opaque random IDs and disable request capture at proxies, tracing agents and dead-letter stores. Do not encode customer data in IDs.

A bearer digest resolves to one tenant before body consumption. PostgreSQL row security is defense in depth against accidental query omissions. A client with arbitrary SQL on the writer login could change the session setting. Keep database credentials inside the service, use a non-owner role and restrict network access.

## Traceability

| Contract | Evidence to review |
| --- | --- |
| A1–A5 | [Store](../src/store.rs), [transaction scenarios](../tests/transactions.rs) |
| A6 | [Schema tests](../tests/contract.rs), [HTTP redaction tests](../tests/http.rs) |
| A7 | [SQLSTATE classification](../src/store.rs), [handler deadline](../src/service.rs) |
| A8–A9 | [Snapshot verifier](../src/verify.rs), [witness mismatch scenarios](../tests/transactions.rs) |
| A10 | [Admission and telemetry](../src/service.rs), [capacity assumptions](operations.md) |
