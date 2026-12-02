//! Pure, local-only matching of caller-supplied USB observations.
//!
//! No discovery, I/O, authorization, activation, readiness or generation tracking.
//! These types are adapter internals, not transport DTOs. Raw identity material
//! must never enter remote responses, logs, or audit events.

use std::{collections::HashSet, fmt};

pub const MAX_RECORDS: usize = 1024;
pub const MAX_SERIAL_BYTES: usize = 256;
pub const MAX_PATH_BYTES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    Usb,
    UsbUart,
    UsbDebug,
}

/// Safe diagnostics contain no input values or candidate identities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InventoryError {
    InvalidUsbId,
    InvalidSerial,
    InvalidPath,
    SnapshotTooLarge,
    DuplicateIdentity,
    Ambiguous,
}

impl fmt::Display for InventoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidUsbId => "USB ID must contain exactly four ASCII hex digits",
            Self::InvalidSerial => "invalid or oversized USB serial",
            Self::InvalidPath => "invalid or oversized inventory path",
            Self::SnapshotTooLarge => "inventory snapshot exceeds record limit",
            Self::DuplicateIdentity => "inventory contains duplicate endpoint identities",
            Self::Ambiguous => "USB selector matches multiple endpoints",
        })
    }
}

impl std::error::Error for InventoryError {}

/// An explicit static selector, or the observed fields of one endpoint.
/// Missing selector fields are wildcards; missing observed fields never satisfy
/// an explicit selector field. Neither parent nor sibling values are inherited.
#[derive(Clone, PartialEq, Eq)]
pub struct UsbSelector {
    kind: DeviceKind,
    vid: u16,
    pid: u16,
    serial: Option<String>,
    interface: Option<u8>,
    port_number: Option<u16>,
    id_path: Option<String>,
}

impl fmt::Debug for UsbSelector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UsbSelector([REDACTED])")
    }
}

impl UsbSelector {
    pub fn new(kind: DeviceKind, vid: &str, pid: &str) -> Result<Self, InventoryError> {
        Ok(Self {
            kind,
            vid: usb_id(vid)?,
            pid: usb_id(pid)?,
            serial: None,
            interface: None,
            port_number: None,
            id_path: None,
        })
    }

    pub fn with_serial(mut self, serial: &str) -> Result<Self, InventoryError> {
        if !bounded_text(serial, MAX_SERIAL_BYTES) {
            return Err(InventoryError::InvalidSerial);
        }
        self.serial = Some(serial.to_owned());
        Ok(self)
    }

    pub fn with_interface(mut self, interface: u8) -> Self {
        self.interface = Some(interface);
        self
    }

    pub fn with_port_number(mut self, port_number: u16) -> Self {
        self.port_number = Some(port_number);
        self
    }

    /// Physical topology (udev ID_PATH), not an endpoint path. Multiple ports
    /// may legitimately share it, so it is not itself a uniqueness guarantee.
    pub fn with_id_path(mut self, id_path: &str) -> Result<Self, InventoryError> {
        if !bounded_text(id_path, MAX_PATH_BYTES) {
            return Err(InventoryError::InvalidPath);
        }
        self.id_path = Some(id_path.to_owned());
        Ok(self)
    }

    fn matches(&self, observed: &Self) -> bool {
        self.kind == observed.kind
            && self.vid == observed.vid
            && self.pid == observed.pid
            && optional_matches(&self.serial, &observed.serial)
            && optional_matches(&self.interface, &observed.interface)
            && optional_matches(&self.port_number, &observed.port_number)
            && optional_matches(&self.id_path, &observed.id_path)
    }
}

fn optional_matches<T: PartialEq>(selector: &Option<T>, observed: &Option<T>) -> bool {
    selector.is_none() || selector == observed
}

fn usb_id(value: &str) -> Result<u16, InventoryError> {
    if value.len() != 4 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(InventoryError::InvalidUsbId);
    }
    u16::from_str_radix(value, 16).map_err(|_| InventoryError::InvalidUsbId)
}

fn bounded_text(value: &str, limit: usize) -> bool {
    !value.is_empty()
        && value.len() <= limit
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

/// Canonical, bounded identity comparison source for the local adapter/core
/// bridge only. This is NOT a hash, credential, generation or global device ID.
/// Equality is useful within the caller's existing identity scope; an absent
/// snapshot still requires a separate offline observation, even after replug.
#[derive(Clone, PartialEq, Eq)]
pub struct CanonicalIdentity(String);

impl fmt::Debug for CanonicalIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CanonicalIdentity([REDACTED])")
    }
}

impl CanonicalIdentity {
    /// Sensitive local adapter boundary. Never serialize or log this value.
    pub fn as_local_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone)]
pub struct SnapshotRecord {
    identity_path: String,
    observed: UsbSelector,
    identity: CanonicalIdentity,
}

impl fmt::Debug for SnapshotRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SnapshotRecord([REDACTED])")
    }
}

impl SnapshotRecord {
    /// `identity_path` is the canonical absolute endpoint identity path supplied
    /// by the caller, not shared parent ID_PATH and not a path opened here.
    /// No filesystem canonicalization or alias resolution is performed.
    pub fn new(identity_path: &str, observed: UsbSelector) -> Result<Self, InventoryError> {
        if !bounded_text(identity_path, MAX_PATH_BYTES)
            || !identity_path.starts_with('/')
            || identity_path[1..]
                .split('/')
                .any(|component| matches!(component, "" | "." | ".."))
        {
            return Err(InventoryError::InvalidPath);
        }
        // Length-delimited optional fields distinguish missing and present and
        // prevent delimiter collisions. Numeric IDs normalize hex case.
        let mut source = format!(
            "dutkit-usb-observation-v1:{:?}:{:04x}:{:04x}:",
            observed.kind, observed.vid, observed.pid
        );
        for field in [
            Some(identity_path.to_owned()),
            observed.serial.clone(),
            observed.interface.map(|value| value.to_string()),
            observed.port_number.map(|value| value.to_string()),
            observed.id_path.clone(),
        ] {
            match field {
                None => source.push_str("-:"),
                Some(value) => {
                    source.push_str(&value.len().to_string());
                    source.push(':');
                    source.push_str(&value);
                    source.push(':');
                }
            }
        }
        Ok(Self {
            identity_path: identity_path.to_owned(),
            observed,
            identity: CanonicalIdentity(source),
        })
    }
}

/// Immutable, validated, caller-supplied observations. Never reads the host.
pub struct Snapshot {
    records: Vec<SnapshotRecord>,
}

impl fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Snapshot")
            .field("record_count", &self.records.len())
            .finish()
    }
}

impl Snapshot {
    pub fn new(records: Vec<SnapshotRecord>) -> Result<Self, InventoryError> {
        if records.len() > MAX_RECORDS {
            return Err(InventoryError::SnapshotTooLarge);
        }
        let mut paths = HashSet::with_capacity(records.len());
        for record in &records {
            if !paths.insert(&record.identity_path) {
                return Err(InventoryError::DuplicateIdentity);
            }
        }
        Ok(Self { records })
    }

    pub fn match_selector(&self, selector: &UsbSelector) -> Result<Match<'_>, InventoryError> {
        self.unique_match(|record| selector.matches(&record.observed))
    }

    /// Exact kind and serial only, across every observed VID/PID. Does not
    /// inherit parent values or select the first of several matching endpoints.
    pub fn match_serial(
        &self,
        kind: DeviceKind,
        serial: &str,
    ) -> Result<Match<'_>, InventoryError> {
        self.unique_match(|record| {
            record.observed.kind == kind && record.observed.serial.as_deref() == Some(serial)
        })
    }

    /// Exact caller-supplied endpoint identity path, not physical ID_PATH.
    /// Alias resolution/canonicalization is the caller's responsibility; no I/O.
    pub fn match_endpoint_path(
        &self,
        kind: DeviceKind,
        path: &str,
    ) -> Result<Match<'_>, InventoryError> {
        self.unique_match(|record| record.observed.kind == kind && record.identity_path == path)
    }

    fn unique_match(
        &self,
        matches: impl Fn(&SnapshotRecord) -> bool,
    ) -> Result<Match<'_>, InventoryError> {
        let mut matches = self
            .records
            .iter()
            .enumerate()
            .filter(|(_, record)| matches(record));
        let Some((index, record)) = matches.next() else {
            return Ok(Match::Offline);
        };
        if matches.next().is_some() {
            return Err(InventoryError::Ambiguous);
        }
        Ok(Match::Unique(OpaqueHandle { index, record }))
    }
}

/// A unique observation is not adapter/service readiness or permission to act.
#[derive(Debug)]
pub enum Match<'a> {
    Offline,
    Unique(OpaqueHandle<'a>),
}

/// Borrowed from exactly one immutable snapshot; cannot resolve against another
/// snapshot or outlive it. Not serializable, a credential, or a remote handle.
pub struct OpaqueHandle<'a> {
    index: usize,
    record: &'a SnapshotRecord,
}

impl fmt::Debug for OpaqueHandle<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OpaqueHandle([REDACTED])")
    }
}

impl OpaqueHandle<'_> {
    /// Process-local position only; order is not identity or preference.
    pub fn record_index(&self) -> usize {
        self.index
    }

    pub fn identity_source(&self) -> &CanonicalIdentity {
        &self.record.identity
    }
}
