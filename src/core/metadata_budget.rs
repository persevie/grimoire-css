//! Shared admission for owned discovery metadata. Content has its own budget.
use super::{GrimoireCssError, input_limits::exceeded};
use std::sync::{
    Arc, LazyLock,
    atomic::{AtomicUsize, Ordering},
};

const MAX_METADATA_BYTES: usize = 64 * 1024 * 1024;
const METADATA_BYTES: &str = "discovery metadata bytes";

/// Whether `error` is a refusal of the discovery metadata budget.
pub(crate) fn is_exhausted(error: &GrimoireCssError) -> bool {
    matches!(error, GrimoireCssError::ResourceLimit { resource, .. } if *resource == METADATA_BYTES)
}
pub(crate) static PROCESS_METADATA_BUDGET: LazyLock<Arc<MetadataBudget>> =
    LazyLock::new(|| Arc::new(MetadataBudget::new(MAX_METADATA_BYTES)));

#[derive(Debug)]
pub(crate) struct MetadataBudget {
    retained: AtomicUsize,
    limit: usize,
}

impl MetadataBudget {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            retained: AtomicUsize::new(0),
            limit,
        }
    }

    pub(crate) fn reservation(self: &Arc<Self>) -> MetadataReservation {
        MetadataReservation {
            budget: self.clone(),
            bytes: 0,
        }
    }

    fn exceeded(&self) -> GrimoireCssError {
        exceeded(METADATA_BYTES, self.limit, (0, 0))
    }
}

#[derive(Debug)]
pub(crate) struct MetadataReservation {
    budget: Arc<MetadataBudget>,
    bytes: usize,
}

impl MetadataReservation {
    pub(crate) fn grow(&mut self, additional: usize) -> Result<(), GrimoireCssError> {
        if additional == 0 {
            return Ok(());
        }
        self.budget
            .retained
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                current
                    .checked_add(additional)
                    .filter(|total| *total <= self.budget.limit)
            })
            .map_err(|_| self.budget.exceeded())?;
        self.bytes += additional;
        Ok(())
    }

    /// The bytes that this reservation holds.
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    pub(crate) fn overflow(&self) -> GrimoireCssError {
        self.budget.exceeded()
    }
}

impl Drop for MetadataReservation {
    fn drop(&mut self) {
        let previous = self
            .budget
            .retained
            .fetch_sub(self.bytes, Ordering::Relaxed);
        debug_assert!(previous >= self.bytes);
    }
}
