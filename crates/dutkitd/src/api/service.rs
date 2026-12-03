use super::{Application, RequestAccess};
use crate::worker::WorkerError;
use dutkit_core::{
    clock::Clock,
    gateway::{Availability, DeviceView, LeaseGrant},
    storage::{JobState, JournalError, StandLease, StandLeaseState},
};
use dutkit_protocol::*;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::time::Duration;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EmptyInput {}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ListInput {
    pub kind: Option<DeviceKind>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lease_projection_uses_the_actual_deadline_not_the_requested_ttl() {
        let application = Application::new(dutkit_core::clock::MonotonicClock::default());
        let grant = |deadline| LeaseGrant {
            lease_id: Id::try_from("lease".to_owned()).unwrap(),
            group_id: Id::try_from("board".to_owned()).unwrap(),
            epoch: 1,
            deadline,
            members: vec![],
        };
        assert_eq!(application.lease(grant(Duration::ZERO)).expires_in_ms, 0);
        // A late projection is not allowed to manufacture another full TTL.
        let projected = application.lease(grant(
            application.clock.elapsed() + Duration::from_millis(1234),
        ));
        assert!(projected.expires_in_ms <= 1234);
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeviceInput {
    device_id: Id,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LeaseInput {
    lease_id: Id,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenewInput {
    lease_id: Id,
    ttl_seconds: TtlSeconds,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StandInput {
    stand_id: Id,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StandAcquireInput {
    stand_id: Id,
    #[serde(default)]
    ttl_seconds: TtlSeconds,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobInput {
    job_id: Id,
}

pub(super) fn parse<T: DeserializeOwned>(args: Value) -> Result<T, ErrorCode> {
    serde_json::from_value(args).map_err(|_| ErrorCode::InvalidArgument)
}
fn value<T: Serialize>(data: T) -> Result<Value, ErrorCode> {
    serde_json::to_value(data).map_err(|_| ErrorCode::OutcomeUnknown)
}
pub(super) fn milliseconds(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
pub(super) fn worker_error(error: WorkerError) -> ErrorCode {
    match error {
        WorkerError::Core(JournalError::Domain(code)) | WorkerError::ReadFailed { code, .. } => {
            code
        }
        _ => ErrorCode::OutcomeUnknown,
    }
}
fn device(view: DeviceView) -> DeviceOutput {
    DeviceOutput {
        device_id: view.device_id,
        kind: view.kind,
        capabilities: view.capabilities,
        availability: match view.availability {
            Availability::Offline => DeviceAvailability::Offline,
            Availability::Ready => DeviceAvailability::Ready,
            Availability::Faulted => DeviceAvailability::Faulted,
        },
        leased: view.leased,
        executing: view.executing,
        reconciliation_required: view.reconciliation_required,
    }
}
fn job_output(job: dutkit_core::storage::JobRecord) -> JobOutput {
    JobOutput {
        job_id: job.id,
        owner: job.owner_id,
        device_id: job.device_id,
        state: match job.state {
            JobState::Queued => JobStatus::Queued,
            JobState::Running => JobStatus::Running,
            JobState::Succeeded => JobStatus::Succeeded,
            JobState::Failed => JobStatus::Failed,
            JobState::Canceled => JobStatus::Canceled,
            JobState::OutcomeUnknown => JobStatus::OutcomeUnknown,
        },
    }
}
impl Application {
    fn stand_lease(&self, lease: StandLease) -> StandLeaseOutput {
        let state = match lease.state {
            StandLeaseState::Active => StandLeaseStatus::Active,
            StandLeaseState::Revoking => StandLeaseStatus::Revoking,
            StandLeaseState::RecoveryRequired => StandLeaseStatus::RecoveryRequired,
            StandLeaseState::Released => StandLeaseStatus::Released,
            StandLeaseState::Expired => StandLeaseStatus::Expired,
            StandLeaseState::Revoked => StandLeaseStatus::Revoked,
            StandLeaseState::Restarted => StandLeaseStatus::Restarted,
        };
        let expires_in_ms = if state == StandLeaseStatus::Active {
            milliseconds(lease.deadline.saturating_sub(self.clock.elapsed()))
        } else {
            0
        };
        StandLeaseOutput {
            lease_id: lease.lease_id,
            stand_id: lease.stand_id,
            state,
            expires_in_ms,
            interfaces: lease
                .interfaces
                .into_iter()
                .map(|interface| StandInterfaceOutput {
                    device_id: interface.device_id,
                    kind: interface.kind,
                    capabilities: interface.capabilities,
                })
                .collect(),
        }
    }

    fn lease(&self, grant: LeaseGrant) -> LeaseOutput {
        LeaseOutput {
            lease_id: grant.lease_id,
            group_id: grant.group_id,
            members: grant
                .members
                .into_iter()
                .map(|member| member.device_id)
                .collect(),
            expires_in_ms: milliseconds(grant.deadline.saturating_sub(self.clock.elapsed())),
        }
    }
    pub(super) async fn dispatch(
        &self,
        access: &RequestAccess,
        name: &str,
        args: Value,
    ) -> ApiResponse<Value> {
        match self.execute(access, name, args).await {
            Ok(data) => ApiResponse::success(access.request_id.clone(), data),
            Err(code) => ApiResponse::failure(access.request_id.clone(), code),
        }
    }
    async fn execute(
        &self,
        access: &RequestAccess,
        name: &str,
        args: Value,
    ) -> Result<Value, ErrorCode> {
        let client = &access.client;
        let request_id = access.request_id.clone();
        match name {
            "lab_list_stands" if self.stand_mode => {
                let _: EmptyInput = parse(args)?;
                value(client.list_stands(request_id).await.map_err(worker_error)?)
            }
            "lab_stand_acquire" if self.stand_mode => {
                let input: StandAcquireInput = parse(args)?;
                value(
                    self.stand_lease(
                        client
                            .stand_acquire(request_id, input.stand_id, input.ttl_seconds)
                            .await
                            .map_err(worker_error)?,
                    ),
                )
            }
            "lab_stand_renew" if self.stand_mode => {
                let input: RenewInput = parse(args)?;
                value(
                    self.stand_lease(
                        client
                            .stand_renew(request_id, input.lease_id, input.ttl_seconds)
                            .await
                            .map_err(worker_error)?,
                    ),
                )
            }
            "lab_stand_release" if self.stand_mode => {
                let input: LeaseInput = parse(args)?;
                value(
                    self.stand_lease(
                        client
                            .stand_release(request_id, input.lease_id)
                            .await
                            .map_err(worker_error)?,
                    ),
                )
            }
            "lab_stand_lease_get" if self.stand_mode => {
                let input: LeaseInput = parse(args)?;
                value(
                    self.stand_lease(
                        client
                            .stand_get(request_id, input.lease_id)
                            .await
                            .map_err(worker_error)?,
                    ),
                )
            }
            "lab_stand_current_lease" if self.stand_mode => {
                let input: StandInput = parse(args)?;
                value(CurrentStandLeaseOutput {
                    lease: client
                        .stand_current(request_id, input.stand_id)
                        .await
                        .map_err(worker_error)?
                        .map(|lease| self.stand_lease(lease)),
                })
            }
            "debug_status" => {
                let input: DeviceInput = parse(args)?;
                value(
                    client
                        .debug_status(request_id, input.device_id)
                        .await
                        .map_err(worker_error)?,
                )
            }
            "lab_health" => {
                let _: EmptyInput = parse(args)?;
                let devices = client
                    .list_devices(request_id, None)
                    .await
                    .map_err(worker_error)?;
                value(HealthOutput {
                    version: env!("CARGO_PKG_VERSION").into(),
                    uptime_ms: milliseconds(self.clock.elapsed()),
                    backend: "mock".into(),
                    devices: devices.len(),
                    ready_adapters: devices
                        .iter()
                        .filter(|d| d.availability == Availability::Ready)
                        .count(),
                })
            }
            "lab_list_devices" => {
                let input: ListInput = parse(args)?;
                value(
                    client
                        .list_devices(request_id, input.kind)
                        .await
                        .map_err(worker_error)?
                        .into_iter()
                        .map(device)
                        .collect::<Vec<_>>(),
                )
            }
            "lab_get_device" => {
                let input: DeviceInput = parse(args)?;
                value(device(
                    client
                        .get_device(request_id, input.device_id)
                        .await
                        .map_err(worker_error)?,
                ))
            }
            "lab_acquire" => {
                let input: AcquireRequest = parse(args)?;
                value(
                    self.lease(
                        client
                            .acquire(request_id, input)
                            .await
                            .map_err(worker_error)?,
                    ),
                )
            }
            "lab_renew" => {
                let input: RenewInput = parse(args)?;
                value(
                    self.lease(
                        client
                            .renew(request_id, input.lease_id, input.ttl_seconds)
                            .await
                            .map_err(worker_error)?,
                    ),
                )
            }
            "lab_release" => {
                let input: LeaseInput = parse(args)?;
                client
                    .release(request_id, input.lease_id)
                    .await
                    .map_err(worker_error)?;
                value(EmptyOutput {})
            }
            "uart_test_exchange" => {
                let input: TestExchangeRequest = parse(args)?;
                let job = client
                    .test_exchange(request_id, input)
                    .await
                    .map_err(worker_error)?;
                value(job_output(job))
            }
            "uart_read_logs" => {
                let input: ReadLogsRequest = parse(args)?;
                value(
                    client
                        .read_logs(request_id, input)
                        .await
                        .map_err(worker_error)?,
                )
            }
            "job_status" => {
                let input: JobInput = parse(args)?;
                let job = client
                    .job(request_id, input.job_id)
                    .await
                    .map_err(worker_error)?;
                value(job_output(job))
            }
            "job_cancel" => {
                let input: JobInput = parse(args)?;
                client
                    .cancel(request_id, input.job_id)
                    .await
                    .map_err(worker_error)?;
                value(EmptyOutput {})
            }
            _ => Err(ErrorCode::NotFound),
        }
    }
}
