# 001 · What belongs in an inference audit trail?

A gateway can report a successful HTTP response before an upstream stream fails. An auditor needs the final disposition, the route class, the billed units and evidence that earlier records still exist. The prompt, generated text and model arguments have no place in that record.

## Boundary

A producer supplies one UUIDv4 batch ID and an ordered list of 1 to 128 events. Each event carries a fresh UUIDv4, a route class, an outcome, a latency and input and output token counts. A batch belongs to the tenant bound to its bearer credential. A request cannot specify its own tenant. Reject unknown fields, duplicate event IDs, malformed IDs, out-of-range values and bodies over 64 KiB. No free-form string enters the event schema.

A **receipt** contains the tenant UUID, a per-tenant sequence starting at one, batch UUID, acceptance time in Unix milliseconds, signing key ID, previous tag and current tag. An independent witness keeps the latest receipt outside the database.

## Acceptance criteria

| Case | Observable result |
| --- | --- |
| A1 · Valid batch | A 201 response follows a durable commit. Its receipt covers the order and every event field. |
| A2 · Same batch, different JSON whitespace or key order | A 200 response returns the original receipt, including after a change of active key. |
| A3 · A previous batch ID carries changed content | A 409 response leaves the tenant head unchanged. |
| A4 · Two writers reuse an event ID across different batches | At most one transaction commits. A conflict rolls back every event in the losing batch. |
| A5 · Two tenants use identical event IDs | Each advances its own sequence independently. |
| A6 · Authentication or schema failure | Return 401, 400, 413 or 415. Logs, metrics and response errors contain no submitted values. |
| A7 · Database contention or admission limit | Bounded retries only for transactions PostgreSQL has aborted. Return 503 and Retry-After on temporary failure. A producer resends the identical batch on unknown outcomes. |
| A8 · Offline audit | A verifier checks every sequence, historical key, tag, event-ID index and head under one snapshot. A missing, modified or reordered batch fails verification. |
| A9 · Valid suffix removed | A witness receipt for the missing range causes verification to fail even if the head has also been rewound. |
| A10 · Capacity | A tenant cannot occupy all writer permits. Expose bounded-cardinality counters, in-flight requests, latency buckets and token counts. |

## Explicit limits

A producer can omit events before submission. A stolen signing key permits new signatures. Truncation after the most recent witnessed receipt can go undetected. Audit does not reconstruct answers or attest to the factual accuracy of usage reported by a gateway. The initial design retains the full sequence. A retention scheme will need independently archived checkpoints and a separate review.
