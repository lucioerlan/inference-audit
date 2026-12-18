-- Compose only. Provision a login through your own identity system in a cluster.
\getenv writer_password AUDIT_PASSWORD
CREATE ROLE audit_api LOGIN PASSWORD :'writer_password' NOSUPERUSER NOBYPASSRLS;
GRANT USAGE ON SCHEMA public TO audit_api;
GRANT SELECT, INSERT ON audit_heads, audit_batches, audit_ids TO audit_api;
GRANT UPDATE (seq, tag) ON audit_heads TO audit_api;
