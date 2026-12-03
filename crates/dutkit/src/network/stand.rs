use super::{Request, Shape, id, ttl};
use clap::Subcommand;
use dutkit_protocol::{Id, TtlSeconds};
use reqwest::Method;
use serde_json::json;

#[derive(Subcommand)]
pub enum StandsCommand {
    /// List stands and caller-visible interfaces.
    List,
}

#[derive(Subcommand)]
pub enum StandCommand {
    /// Manage or inspect a stand lease.
    Lease {
        #[command(subcommand)]
        command: StandLeaseCommand,
    },
}

#[derive(Subcommand)]
pub enum StandLeaseCommand {
    /// Acquire a stand. After a lost response, inspect with `stand lease current`.
    Acquire {
        #[arg(value_parser = id)]
        stand_id: Id,
        #[arg(long, default_value = "60", value_parser = ttl)]
        ttl: TtlSeconds,
    },
    /// Renew a stand lease. After a lost response, inspect with `stand lease get`.
    Renew {
        #[arg(value_parser = id)]
        lease_id: Id,
        #[arg(long, value_parser = ttl)]
        ttl: TtlSeconds,
    },
    /// Release a stand lease. After a lost response, inspect with `stand lease get`.
    Release {
        #[arg(value_parser = id)]
        lease_id: Id,
    },
    /// Read the authenticated principal's lease by ID.
    Get {
        #[arg(value_parser = id)]
        lease_id: Id,
    },
    /// Read the authenticated principal's current lease for a stand, if any.
    Current {
        #[arg(value_parser = id)]
        stand_id: Id,
    },
}

impl StandLeaseCommand {
    pub(super) fn request(&self) -> Request {
        match self {
            Self::Acquire { stand_id, ttl } => {
                let mut request =
                    Request::new(Method::POST, "stand-leases".into(), Shape::StandLease);
                request.body = Some(json!({"stand_id": stand_id, "ttl_seconds": ttl}));
                request
            }
            Self::Renew { lease_id, ttl } => {
                let mut request = Request::new(
                    Method::POST,
                    format!("stand-leases/{}/renew", lease_id.as_str()),
                    Shape::StandLease,
                );
                request.body = Some(json!({"ttl_seconds": ttl}));
                request
            }
            Self::Release { lease_id } => Request::new(
                Method::DELETE,
                format!("stand-leases/{}", lease_id.as_str()),
                Shape::StandLease,
            ),
            Self::Get { lease_id } => Request::new(
                Method::GET,
                format!("stand-leases/{}", lease_id.as_str()),
                Shape::StandLease,
            ),
            Self::Current { stand_id } => Request::new(
                Method::GET,
                format!("stands/{}/lease", stand_id.as_str()),
                Shape::CurrentStandLease,
            ),
        }
    }
}
