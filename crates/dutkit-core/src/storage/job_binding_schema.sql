CREATE TABLE lease_jobs (
    job_id TEXT PRIMARY KEY NOT NULL REFERENCES jobs(id),
    lease_id TEXT NOT NULL REFERENCES leases(id)
);
-- Retained indefinitely: deleting these keys could replay a side effect.
-- No UART payloads or client-supplied commands are stored here.
CREATE TABLE exchange_requests (
    principal_id TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    job_id TEXT NOT NULL UNIQUE REFERENCES jobs(id),
    device_id TEXT NOT NULL REFERENCES registry(device_id),
    lease_id TEXT NOT NULL REFERENCES leases(id),
    test_profile_id TEXT NOT NULL,
    timeout_ms INTEGER NOT NULL CHECK (timeout_ms BETWEEN 100 AND 5000),
    dispatched INTEGER NOT NULL DEFAULT 0 CHECK (dispatched IN (0, 1)),
    PRIMARY KEY (principal_id, idempotency_key)
);
