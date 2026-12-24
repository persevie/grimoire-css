//! Process-wide prepared-byte admission follows the final shared text owner.
use super::{GrimoireCssError, input_limits::exceeded};
use once_cell::sync::Lazy;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

pub(crate) const MAX_PREPARED_BYTES: usize = 64 * 1024 * 1024;

pub(crate) struct OutputBudget {
    used: AtomicUsize,
    limit: usize,
}

impl OutputBudget {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            used: AtomicUsize::new(0),
            limit,
        }
    }

    pub(crate) fn reserve(
        self: &Arc<Self>,
        bytes: usize,
    ) -> Result<OutputReservation, GrimoireCssError> {
        self.used
            .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(bytes).filter(|&next| next <= self.limit)
            })
            .map_err(|_| exceeded("prepared output bytes", self.limit, (0, 0)))?;
        Ok(OutputReservation {
            budget: self.clone(),
            bytes,
        })
    }
}

pub(crate) struct OutputReservation {
    budget: Arc<OutputBudget>,
    bytes: usize,
}

impl Drop for OutputReservation {
    fn drop(&mut self) {
        self.budget.used.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

pub(crate) static PROCESS_OUTPUT_BUDGET: Lazy<Arc<OutputBudget>> =
    Lazy::new(|| Arc::new(OutputBudget::new(MAX_PREPARED_BYTES)));
