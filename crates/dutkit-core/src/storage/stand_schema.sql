CREATE TABLE stands (id TEXT PRIMARY KEY NOT NULL);
CREATE TABLE stand_groups (
    group_id TEXT PRIMARY KEY NOT NULL REFERENCES resource_groups(id),
    stand_id TEXT NOT NULL REFERENCES stands(id)
);
CREATE INDEX groups_by_stand ON stand_groups(stand_id, group_id);

CREATE TABLE stand_leases (
    id TEXT PRIMARY KEY NOT NULL,
    epoch INTEGER NOT NULL CHECK (epoch > 0),
    owner_id TEXT NOT NULL,
    stand_id TEXT NOT NULL REFERENCES stands(id),
    deadline_ns INTEGER NOT NULL CHECK (deadline_ns >= 0),
    state TEXT NOT NULL CHECK (state IN ('active', 'released', 'expired', 'revoked', 'restarted'))
);
-- Every physical group belongs to exactly one registered stand. Reserving
-- that stand reserves all of its groups without separate partial reservations.
CREATE UNIQUE INDEX one_active_lease_per_stand ON stand_leases(stand_id) WHERE state = 'active';
CREATE TABLE stand_lease_interfaces (
    lease_id TEXT NOT NULL REFERENCES stand_leases(id),
    device_id TEXT NOT NULL REFERENCES registry(device_id),
    generation INTEGER NOT NULL CHECK (generation >= 0),
    kind TEXT NOT NULL CHECK (kind IN ('uart', 'debug_probe', 'usb')),
    capabilities INTEGER NOT NULL CHECK (
        typeof(capabilities) = 'integer' AND capabilities BETWEEN 0 AND 31
        AND (kind = 'uart' OR (capabilities & 16) = 0)
    ),
    PRIMARY KEY (lease_id, device_id)
);
CREATE TABLE stand_lease_audit (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    epoch INTEGER NOT NULL,
    timestamp_unix_ms INTEGER NOT NULL CHECK (timestamp_unix_ms >= 0),
    duration_ms INTEGER NOT NULL CHECK (duration_ms >= 0),
    principal_id TEXT,
    request_id TEXT,
    lease_id TEXT NOT NULL REFERENCES stand_leases(id),
    action TEXT NOT NULL CHECK (action IN ('acquired', 'renewed', 'released', 'expired', 'revoked', 'restarted'))
);
