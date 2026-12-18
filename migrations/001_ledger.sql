BEGIN;
CREATE TABLE audit_heads (
    tenant uuid PRIMARY KEY,
    seq bigint NOT NULL CHECK (seq >= 0),
    tag bytea NOT NULL CHECK (octet_length(tag) = 32)
);
CREATE TABLE audit_batches (
    tenant uuid NOT NULL REFERENCES audit_heads (tenant),
    seq bigint NOT NULL CHECK (seq > 0),
    batch_id uuid NOT NULL,
    accepted_ms bigint NOT NULL CHECK (accepted_ms > 0),
    key_id integer NOT NULL CHECK (key_id > 0),
    previous bytea NOT NULL CHECK (octet_length(previous) = 32),
    tag bytea NOT NULL CHECK (octet_length(tag) = 32),
    payload jsonb NOT NULL,
    PRIMARY KEY (tenant, seq),
    UNIQUE (tenant, batch_id),
    CHECK (jsonb_typeof(payload) = 'object'),
    CHECK (payload ? 'events' AND jsonb_array_length(payload->'events') BETWEEN 1 AND 128)
);
CREATE TABLE audit_ids (
    tenant uuid NOT NULL,
    event_id uuid NOT NULL,
    seq bigint NOT NULL,
    PRIMARY KEY (tenant, event_id),
    FOREIGN KEY (tenant, seq) REFERENCES audit_batches (tenant, seq)
);
CREATE INDEX audit_ids_by_batch ON audit_ids (tenant, seq);

-- Grant privileges separately. The API must never use the migration role.
DO $$
DECLARE rel regclass;
BEGIN
    FOREACH rel IN ARRAY ARRAY['audit_heads'::regclass, 'audit_batches'::regclass, 'audit_ids'::regclass]
    LOOP
        EXECUTE format('ALTER TABLE %s ENABLE ROW LEVEL SECURITY', rel);
        EXECUTE format('ALTER TABLE %s FORCE ROW LEVEL SECURITY', rel);
        EXECUTE format(
          'CREATE POLICY isolation ON %s USING (tenant = nullif(current_setting(''audit.tenant'', true), '''')::uuid) WITH CHECK (tenant = nullif(current_setting(''audit.tenant'', true), '''')::uuid)', rel
        );
    END LOOP;
END $$;
COMMIT;
