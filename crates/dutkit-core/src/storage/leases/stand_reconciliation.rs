use super::{GatewayCore, require_ready};
use crate::{
    clock::Clock,
    resources::{DeviceCatalog, DeviceObservation},
    storage::{JournalContext, JournalError, read_id, stands},
};
use dutkit_protocol::{ErrorCode, Id};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::{collections::BTreeMap, sync::Arc, time::Instant};

/// Trusted local snapshot, never a request DTO or an I/O permit.
#[derive(Debug, Clone)]
pub struct StandReconciliationPlan {
    scope: Arc<()>,
    epoch: u64,
    stand_id: Id,
    snapshot: Snapshot,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    lease_id: Id,
    lease_epoch: u64,
    revision: u64,
    members: Vec<(Id, u64)>,
    channels: Vec<u64>,
    blocks: Vec<(Id, u64)>,
}

impl StandReconciliationPlan {
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn revision(&self) -> u64 {
        self.snapshot.revision
    }

    pub fn stand_id(&self) -> &Id {
        &self.stand_id
    }

    pub fn lease_id(&self) -> &Id {
        &self.snapshot.lease_id
    }

    pub fn members(&self) -> impl ExactSizeIterator<Item = &Id> {
        self.snapshot.members.iter().map(|(id, _)| id)
    }

    pub fn blocked_groups(&self) -> impl Iterator<Item = &Id> {
        self.snapshot.blocks.iter().map(|(id, _)| id)
    }
}

impl<C: Clock> GatewayCore<C> {
    pub fn plan_stand_reconciliation(
        &mut self,
        stand_id: &Id,
    ) -> Result<StandReconciliationPlan, JournalError> {
        self.require_stand_mode(true)?;
        self.now()?;
        let result = snapshot(
            &self.journal.connection,
            &self.journal.catalog,
            &self.observations,
            stand_id,
        )
        .map(|snapshot| StandReconciliationPlan {
            scope: self.journal.runtime_scope.clone(),
            epoch: self.journal.epoch,
            stand_id: stand_id.clone(),
            snapshot,
        });
        self.outcome(result)
    }

    /// Only the serialized local operator path may call this, after authorization,
    /// exact approval and fresh mock stop/identity inspection of each member in
    /// the same turn. `stopped_members` is trusted adapter evidence, never wire input.
    pub fn apply_stand_reconciliation(
        &mut self,
        plan: &StandReconciliationPlan,
        context: &JournalContext,
        stopped_members: &[Id],
    ) -> Result<(), JournalError> {
        self.require_stand_mode(true)?;
        self.now()?;
        if !Arc::ptr_eq(&plan.scope, &self.journal.runtime_scope)
            || plan.epoch != self.journal.epoch
            || !plan.members().eq(stopped_members)
        {
            return Err(ErrorCode::OutcomeUnknown.into());
        }
        let started = Instant::now();
        let result = (|| {
            let tx = self
                .journal
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let current = snapshot(
                &tx,
                &self.journal.catalog,
                &self.observations,
                &plan.stand_id,
            )
            .map_err(|error| match error {
                JournalError::Domain(ErrorCode::NotFound) => ErrorCode::OutcomeUnknown.into(),
                other => other,
            })?;
            if current != plan.snapshot {
                return Err(ErrorCode::OutcomeUnknown.into());
            }
            let stopped = tx.execute(
                "UPDATE stand_channels SET state = 'stopped' WHERE lease_id = ?1 AND state = 'uncertain'",
                [current.lease_id.as_str()],
            )?;
            // Clearance establishes quiescence. It never completes an old job or
            // removes its independent group block, and never reactivates the lease.
            let terminal = if current.lease_epoch == plan.epoch {
                "revoked"
            } else {
                "restarted"
            };
            let retired = tx.execute(
                "UPDATE stand_leases SET state = ?2 WHERE id = ?1 AND state = 'recovery_required'",
                params![current.lease_id.as_str(), terminal],
            )?;
            if stopped != current.channels.len() || retired != 1 {
                return Err(JournalError::Unavailable);
            }
            stands::audit(
                &tx,
                plan.epoch,
                Some(context),
                &current.lease_id,
                terminal,
                started,
            )?;
            tx.commit()?;
            Ok(())
        })();
        self.outcome(result)
    }
}

fn snapshot(
    connection: &Connection,
    catalog: &DeviceCatalog,
    observations: &BTreeMap<String, DeviceObservation>,
    stand_id: &Id,
) -> Result<Snapshot, JournalError> {
    let stand = catalog.stand(stand_id.as_str())?;
    let (lease_id, lease_epoch) = connection
        .query_row(
            "SELECT id, epoch FROM stand_leases WHERE stand_id = ?1 AND state = 'recovery_required'",
            [stand_id.as_str()],
            |row| Ok((read_id(row, 0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(ErrorCode::NotFound)?;
    let revision = connection.query_row(
        "SELECT MAX(sequence) FROM stand_lease_audit WHERE lease_id = ?1 AND action = 'recovery_required'",
        [lease_id.as_str()],
        |row| row.get(0),
    )?;
    let busy: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM jobs JOIN stand_groups USING (group_id)
                       WHERE stand_id = ?1 AND jobs.state IN ('queued', 'running'))
             OR EXISTS(SELECT 1 FROM stand_channels JOIN stand_groups USING (group_id)
                       WHERE stand_id = ?1 AND stand_channels.state <> 'stopped'
                         AND (lease_id <> ?2 OR stand_channels.state <> 'uncertain'))",
        params![stand_id.as_str(), lease_id.as_str()],
        |row| row.get(0),
    )?;
    if busy {
        return Err(ErrorCode::Busy.into());
    }
    let mut query = connection.prepare(
        "SELECT device_id FROM stand_lease_interfaces WHERE lease_id = ?1 ORDER BY device_id",
    )?;
    let leased_members = query
        .query_map([lease_id.as_str()], |row| read_id(row, 0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if leased_members != stand.members() {
        return Err(ErrorCode::OutcomeUnknown.into());
    }
    let members = leased_members
        .into_iter()
        .map(|id| {
            require_ready(observations, id.as_str())?;
            let generation = observations[id.as_str()]
                .generation()
                .ok_or(ErrorCode::OutcomeUnknown)?;
            Ok((id, generation))
        })
        .collect::<Result<_, JournalError>>()?;
    let mut query = connection.prepare(
        "SELECT sequence FROM stand_channels WHERE lease_id = ?1 AND state = 'uncertain' ORDER BY sequence",
    )?;
    let channels = query
        .query_map([lease_id.as_str()], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut query = connection.prepare(
        "SELECT group_id, revision FROM blocks JOIN stand_groups USING (group_id)
         WHERE stand_id = ?1 ORDER BY group_id",
    )?;
    let blocks = query
        .query_map([stand_id.as_str()], |row| {
            Ok((read_id(row, 0)?, row.get(1)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Snapshot {
        lease_id,
        lease_epoch,
        revision,
        members,
        channels,
        blocks,
    })
}
