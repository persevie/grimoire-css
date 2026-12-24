//! Caller-owned cancellation shared with a worker; never resets an old request.
use super::GrimoireCssError;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

#[derive(Clone, Default)]
pub(crate) struct BuildCancellation {
    flag: Arc<AtomicBool>,
    request: Option<(Arc<AtomicU64>, u64)>,
}

#[derive(Clone, Default)]
pub(crate) struct RequestGeneration(Arc<AtomicU64>);
impl RequestGeneration {
    pub(crate) fn current(&self) -> u64 {
        self.0.load(Ordering::Acquire)
    }
    pub(crate) fn advance(&self) -> Result<u64, GrimoireCssError> {
        self.0
            .try_update(Ordering::AcqRel, Ordering::Acquire, |v| v.checked_add(1))
            .map(|old| old + 1)
            .map_err(|_| GrimoireCssError::RuntimeError("request generation overflow".into()))
    }
    pub(crate) fn bind(&self, cancel: &BuildCancellation) -> BuildCancellation {
        self.bind_ticket(cancel, self.current())
    }
    pub(crate) fn bind_ticket(&self, cancel: &BuildCancellation, ticket: u64) -> BuildCancellation {
        BuildCancellation {
            flag: cancel.flag.clone(),
            request: Some((self.0.clone(), ticket)),
        }
    }
}

impl BuildCancellation {
    pub(crate) fn signal_flag(&self) -> Arc<AtomicBool> {
        self.flag.clone()
    }
    pub(crate) fn cancel(&self) {
        self.flag.store(true, Ordering::Release);
    }
    pub(crate) fn request_generation(&self) -> Option<u64> {
        self.request.as_ref().map(|(_, expected)| *expected)
    }
    /// An admitted commit may finish its old request ticket, but caller cancellation
    /// still rolls back the transaction. Request fencing remains a pre-commit check.
    pub(crate) fn check_caller(&self) -> Result<(), GrimoireCssError> {
        if self.flag.load(Ordering::Acquire) {
            Err(GrimoireCssError::Cancelled)
        } else {
            Ok(())
        }
    }

    pub(crate) fn check(&self) -> Result<(), GrimoireCssError> {
        if self.flag.load(Ordering::Acquire)
            || self
                .request
                .as_ref()
                .is_some_and(|(current, expected)| current.load(Ordering::Acquire) != *expected)
        {
            Err(GrimoireCssError::Cancelled)
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn request_tickets_keep_caller_cancel_and_never_wrap_into_an_old_request() {
        let generation = RequestGeneration::default();
        let caller = BuildCancellation::default();
        let old = generation.bind(&caller);
        generation.advance().unwrap();
        assert!(matches!(old.check(), Err(GrimoireCssError::Cancelled)));
        let latest = generation.bind(&caller);
        latest.check().unwrap();
        caller.cancel();
        assert!(matches!(latest.check(), Err(GrimoireCssError::Cancelled)));
        let other = RequestGeneration::default();
        other.bind(&BuildCancellation::default()).check().unwrap();
        generation.0.store(u64::MAX, Ordering::Release);
        assert!(generation.advance().is_err());
        assert_eq!(generation.current(), u64::MAX);
    }
}
