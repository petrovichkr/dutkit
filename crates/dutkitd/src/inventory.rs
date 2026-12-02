//! Trusted local binding review over approved definitions and supplied snapshots.
//! No discovery, adapters, authorization, readiness, observations or core mutation.
//! These non-serializable results must never become public inventory DTOs.

use std::collections::{BTreeMap, HashMap};

use dutkit_core::{
    config::DeviceConfig,
    resources::{DeviceCatalog, DeviceIdentity},
};
use dutkit_hardware::inventory::{
    DeviceKind, InventoryError, Match, OpaqueHandle, Snapshot, UsbSelector,
};
use sha2::{Digest, Sha256};

/// A unique endpoint match is not ready, activated or authorized for use.
#[derive(Debug)]
pub struct MatchedEndpoint<'snapshot> {
    handle: OpaqueHandle<'snapshot>,
}

impl<'snapshot> MatchedEndpoint<'snapshot> {
    pub fn handle(&self) -> &OpaqueHandle<'snapshot> {
        &self.handle
    }

    /// Opaque comparison value for a future explicit local adapter boundary.
    /// Not a global identifier, permission or readiness observation. Never emit
    /// it remotely or use it to erase an intervening offline observation.
    pub fn local_comparison_identity(&self) -> DeviceIdentity {
        let mut digest = Sha256::new();
        digest.update(b"dutkit-local-inventory-comparison-v1\0");
        digest.update(self.handle.identity_source().as_local_str().as_bytes());
        let hex: String = digest
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let value = format!("inventory-v1:{hex}");
        // Fixed ASCII prefix plus 64 hex digits is within DeviceIdentity bounds,
        // even when the underlying canonical source exceeds 1024 bytes.
        DeviceIdentity::try_from(value).expect("fixed-length inventory comparison digest")
    }
}

#[derive(Debug)]
pub enum CatalogMatch<'snapshot> {
    Offline,
    Unique(MatchedEndpoint<'snapshot>),
    /// Multiple candidates or a shared endpoint claim; never pick a winner.
    Ambiguous,
}

/// Exactly the approved logical IDs, in catalog order. Borrows observations,
/// not the catalog; cannot be cloned, deserialized or used with another snapshot.
#[derive(Debug)]
pub struct CatalogMatches<'snapshot> {
    entries: BTreeMap<String, CatalogMatch<'snapshot>>,
}

impl<'snapshot> CatalogMatches<'snapshot> {
    pub fn get(&self, logical_id: &str) -> Option<&CatalogMatch<'snapshot>> {
        self.entries.get(logical_id)
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&str, &CatalogMatch<'snapshot>)> {
        self.entries.iter().map(|(id, state)| (id.as_str(), state))
    }
}

/// Pure review/binding plan only. Config selectors retain their existing exact
/// semantics: USB VID/PID/serial, debug serial, UART endpoint by-id path. A path
/// alias must already be represented consistently by the trusted snapshot caller.
/// Unrepresentable selectors cannot match a validated observation, so stay offline.
///
/// Handles cannot escape their snapshot:
/// ```compile_fail
/// use dutkit_core::resources::DeviceCatalog;
/// use dutkit_hardware::inventory::Snapshot;
/// use dutkitd::inventory::{CatalogMatches, match_catalog};
/// fn escape(catalog: &DeviceCatalog) -> CatalogMatches<'static> {
///     let snapshot = Snapshot::new(vec![]).unwrap();
///     match_catalog(catalog, &snapshot)
/// }
/// ```
pub fn match_catalog<'snapshot>(
    catalog: &DeviceCatalog,
    snapshot: &'snapshot Snapshot,
) -> CatalogMatches<'snapshot> {
    let entries = catalog
        .devices()
        .map(|definition| {
            let matched = match definition.configuration() {
                DeviceConfig::Uart { selector, .. } => {
                    snapshot.match_endpoint_path(DeviceKind::UsbUart, &selector.by_id)
                }
                DeviceConfig::DebugProbe { selector, .. } => {
                    snapshot.match_serial(DeviceKind::UsbDebug, &selector.serial)
                }
                DeviceConfig::Usb { selector, .. } => {
                    UsbSelector::new(DeviceKind::Usb, &selector.vid, &selector.pid)
                        .and_then(|usb| usb.with_serial(&selector.serial))
                        .and_then(|usb| snapshot.match_selector(&usb))
                }
            };
            let state = match matched {
                Ok(Match::Unique(handle)) => CatalogMatch::Unique(MatchedEndpoint { handle }),
                Err(InventoryError::Ambiguous) => CatalogMatch::Ambiguous,
                Ok(Match::Offline) | Err(_) => CatalogMatch::Offline,
            };
            (definition.id().as_str().to_owned(), state)
        })
        .collect();
    let mut matched = CatalogMatches { entries };
    reject_shared_endpoints(&mut matched);
    matched
}

fn reject_shared_endpoints(matched: &mut CatalogMatches<'_>) {
    // Every handle here comes from the same immutable snapshot, so its record
    // index is sufficient for detecting duplicate claims, not device identity.
    let mut claims = HashMap::<usize, usize>::new();
    for state in matched.entries.values() {
        if let CatalogMatch::Unique(endpoint) = state {
            *claims.entry(endpoint.handle.record_index()).or_default() += 1;
        }
    }
    for state in matched.entries.values_mut() {
        if let CatalogMatch::Unique(endpoint) = state
            && claims[&endpoint.handle.record_index()] > 1
        {
            *state = CatalogMatch::Ambiguous;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dutkit_hardware::inventory::SnapshotRecord;

    #[test]
    fn duplicate_endpoint_claims_all_fail_closed_without_hiding_other_matches() {
        // Validated config currently excludes overlapping same-kind selectors.
        // Exercise the defensive guard directly, without weakening that schema.
        let selector = UsbSelector::new(DeviceKind::Usb, "0001", "0001").unwrap();
        let snapshot = Snapshot::new(vec![
            SnapshotRecord::new("/private/one", selector.clone()).unwrap(),
            SnapshotRecord::new("/private/two", selector.clone()).unwrap(),
        ])
        .unwrap();
        let mut matched = CatalogMatches {
            entries: BTreeMap::new(),
        };
        for id in ["first", "second", "third", "unrelated"] {
            let path = if id == "unrelated" {
                "/private/two"
            } else {
                "/private/one"
            };
            let Match::Unique(handle) =
                snapshot.match_endpoint_path(DeviceKind::Usb, path).unwrap()
            else {
                panic!("expected unique endpoint");
            };
            matched.entries.insert(
                id.to_owned(),
                CatalogMatch::Unique(MatchedEndpoint { handle }),
            );
        }
        reject_shared_endpoints(&mut matched);
        for id in ["first", "second", "third"] {
            assert!(matches!(matched.get(id), Some(CatalogMatch::Ambiguous)));
        }
        assert!(matches!(
            matched.get("unrelated"),
            Some(CatalogMatch::Unique(_))
        ));
    }
}
