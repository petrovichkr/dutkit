use dutkit_protocol::ErrorCode;
use std::time::{Duration, Instant};

/// Process-local monotonic time only; not a persisted UTC timestamp.
pub trait Clock {
    fn elapsed(&self) -> Duration;
}

#[derive(Clone)]
pub struct MonotonicClock(Instant);

impl Default for MonotonicClock {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl Clock for MonotonicClock {
    fn elapsed(&self) -> Duration {
        self.0.elapsed()
    }
}

#[derive(Default)]
pub struct ManualClock(Duration);

impl ManualClock {
    pub fn advance(&mut self, duration: Duration) -> Result<(), ErrorCode> {
        self.0 = self
            .0
            .checked_add(duration)
            .ok_or(ErrorCode::InvalidArgument)?;
        Ok(())
    }
}

impl Clock for ManualClock {
    fn elapsed(&self) -> Duration {
        self.0
    }
}
