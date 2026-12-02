CREATE TABLE metadata (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    epoch INTEGER NOT NULL CHECK (epoch >= 0),
    next_job INTEGER NOT NULL CHECK (next_job >= 0),
    next_lease INTEGER NOT NULL CHECK (next_lease >= 0)
);
INSERT INTO metadata VALUES (1, 0, 0, 0);

CREATE TABLE resource_groups (id TEXT PRIMARY KEY NOT NULL);
CREATE TABLE registry (
    device_id TEXT PRIMARY KEY NOT NULL,
    group_id TEXT NOT NULL REFERENCES resource_groups(id),
    UNIQUE (device_id, group_id)
);

CREATE TABLE jobs (
    id TEXT PRIMARY KEY NOT NULL,
    epoch INTEGER NOT NULL CHECK (epoch > 0),
    owner_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    device_id TEXT NOT NULL,
    group_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN (
        'queued', 'running', 'succeeded', 'failed', 'canceled', 'outcome_unknown'
    )),
    FOREIGN KEY (device_id, group_id) REFERENCES registry(device_id, group_id)
);
CREATE UNIQUE INDEX one_active_job_per_group ON jobs(group_id)
    WHERE state IN ('queued', 'running');

CREATE TABLE leases (
    id TEXT PRIMARY KEY NOT NULL,
    epoch INTEGER NOT NULL CHECK (epoch > 0),
    owner_id TEXT NOT NULL,
    device_id TEXT NOT NULL,
    group_id TEXT NOT NULL,
    deadline_ns INTEGER NOT NULL CHECK (deadline_ns >= 0),
    state TEXT NOT NULL CHECK (state IN ('active', 'released', 'expired', 'identity_changed', 'restarted')),
    FOREIGN KEY (device_id, group_id) REFERENCES registry(device_id, group_id)
);
CREATE UNIQUE INDEX one_active_lease_per_group ON leases(group_id) WHERE state = 'active';
CREATE TABLE lease_members (
    lease_id TEXT NOT NULL REFERENCES leases(id),
    device_id TEXT NOT NULL REFERENCES registry(device_id),
    generation INTEGER NOT NULL CHECK (generation >= 0),
    capabilities INTEGER NOT NULL CHECK (capabilities BETWEEN 0 AND 15),
    PRIMARY KEY (lease_id, device_id)
);
CREATE TABLE lease_jobs (
    job_id TEXT PRIMARY KEY NOT NULL REFERENCES jobs(id),
    lease_id TEXT NOT NULL REFERENCES leases(id)
);
-- Retained indefinitely in the PoC: deleting these keys could replay a side effect.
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
CREATE TABLE lease_audit (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    epoch INTEGER NOT NULL,
    timestamp_unix_ms INTEGER NOT NULL CHECK (timestamp_unix_ms >= 0),
    duration_ms INTEGER NOT NULL CHECK (duration_ms >= 0),
    principal_id TEXT,
    request_id TEXT,
    device_id TEXT NOT NULL,
    group_id TEXT NOT NULL,
    lease_id TEXT NOT NULL REFERENCES leases(id),
    action TEXT NOT NULL CHECK (action IN ('acquired', 'renewed', 'released', 'expired', 'invalidated', 'recovered')),
    result TEXT NOT NULL CHECK (result IN ('active', 'released', 'expired', 'identity_changed', 'restarted'))
);

CREATE TABLE blocks (
    revision INTEGER PRIMARY KEY AUTOINCREMENT,
    group_id TEXT NOT NULL UNIQUE REFERENCES resource_groups(id),
    job_id TEXT NOT NULL REFERENCES jobs(id),
    reason TEXT NOT NULL CHECK (reason IN (
        'restarted_operation', 'uncertain_result', 'cleanup_failed', 'observation_changed'
    ))
);

CREATE TABLE audit (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    epoch INTEGER NOT NULL,
    timestamp_unix_ms INTEGER NOT NULL CHECK (timestamp_unix_ms >= 0),
    duration_ms INTEGER NOT NULL CHECK (duration_ms >= 0),
    principal_id TEXT,
    request_id TEXT,
    device_id TEXT NOT NULL,
    group_id TEXT NOT NULL,
    job_id TEXT NOT NULL REFERENCES jobs(id),
    action TEXT NOT NULL CHECK (action IN ('queued', 'started', 'finished', 'canceled', 'recovered', 'observation_changed')),
    result TEXT NOT NULL CHECK (result IN (
        'queued', 'running', 'succeeded', 'failed', 'canceled', 'outcome_unknown'
    ))
);
