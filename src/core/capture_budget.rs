//! Lifetime accounting for retained input text, shared across builders.
use super::{GrimoireCssError, input_limits::exceeded};
use std::sync::{Arc, LazyLock, Mutex};

const MAX_CAPTURE_BYTES: usize = 256 * 1024 * 1024;
const MAX_CAPTURE_FILES: usize = 10_000;

/// The resource of the error that a reservation returns when the retained bytes would exceed
/// the budget.
const CAPTURED_BYTES: &str = "captured content bytes";
/// The resource of the error that a reservation returns when the budget holds its most files.
const CAPTURED_FILES: &str = "captured files";

/// True when `error` reports an exhausted capture budget: its bytes or its files. A single
/// text larger than the whole budget is reported the same way.
pub(crate) fn is_exhausted(error: &GrimoireCssError) -> bool {
    matches!(
        error,
        GrimoireCssError::ResourceLimit { resource, .. }
            if *resource == CAPTURED_BYTES || *resource == CAPTURED_FILES
    )
}

pub(crate) static PROCESS_CAPTURE_BUDGET: LazyLock<Arc<CaptureBudget>> =
    LazyLock::new(|| Arc::new(CaptureBudget::new(MAX_CAPTURE_BYTES, MAX_CAPTURE_FILES)));

#[derive(Default, Debug)]
struct Retained {
    bytes: usize,
    files: usize,
    /// The most files that reservations held at one time.
    #[cfg(test)]
    peak_files: usize,
    /// The most bytes that reservations held at one time.
    #[cfg(test)]
    peak_bytes: usize,
}

#[derive(Debug)]
pub(crate) struct CaptureBudget {
    retained: Mutex<Retained>,
    max_bytes: usize,
    max_files: usize,
}

impl CaptureBudget {
    pub(crate) fn new(max_bytes: usize, max_files: usize) -> Self {
        Self {
            retained: Mutex::new(Retained::default()),
            max_bytes,
            max_files,
        }
    }

    pub(crate) fn reserve(self: &Arc<Self>, bytes: usize) -> Result<Reservation, GrimoireCssError> {
        let mut retained = self.retained.lock().map_err(|_| {
            GrimoireCssError::RuntimeError("Capture budget lock is poisoned".into())
        })?;
        if bytes > self.max_bytes - retained.bytes {
            return Err(exceeded(CAPTURED_BYTES, self.max_bytes, (0, 0)));
        }
        if retained.files == self.max_files {
            return Err(exceeded(CAPTURED_FILES, self.max_files, (0, 0)));
        }
        retained.bytes += bytes;
        retained.files += 1;
        #[cfg(test)]
        {
            retained.peak_files = retained.peak_files.max(retained.files);
            retained.peak_bytes = retained.peak_bytes.max(retained.bytes);
        }
        Ok(Reservation {
            budget: self.clone(),
            bytes,
        })
    }

    /// The bytes and files that live reservations hold.
    #[cfg(test)]
    pub(crate) fn retained(&self) -> (usize, usize) {
        let retained = self.retained.lock().unwrap();
        (retained.bytes, retained.files)
    }

    /// The most files that reservations of this budget held at one time.
    #[cfg(test)]
    pub(crate) fn peak_files(&self) -> usize {
        self.retained.lock().unwrap().peak_files
    }

    /// The most bytes that reservations of this budget held at one time.
    #[cfg(test)]
    pub(crate) fn peak_bytes(&self) -> usize {
        self.retained.lock().unwrap().peak_bytes
    }
}

#[derive(Debug)]
pub(crate) struct Reservation {
    budget: Arc<CaptureBudget>,
    bytes: usize,
}

impl Reservation {
    /// Charge a buffer's next requested capacity before allocating it.
    /// A metadata hint may use less than the preferred capacity, never less
    /// than the bytes already read into the stack chunk.
    pub(crate) fn reserve_capacity(
        &mut self,
        minimum: usize,
        preferred: usize,
    ) -> Result<usize, GrimoireCssError> {
        debug_assert!(minimum <= preferred);
        if preferred <= self.bytes {
            return Ok(self.bytes);
        }
        let mut retained = self.budget.retained.lock().map_err(|_| {
            GrimoireCssError::RuntimeError("Capture budget lock is poisoned".into())
        })?;
        let available = self.bytes + (self.budget.max_bytes - retained.bytes);
        if minimum > available {
            return Err(exceeded(CAPTURED_BYTES, self.budget.max_bytes, (0, 0)));
        }
        let capacity = preferred.min(available);
        retained.bytes += capacity - self.bytes;
        #[cfg(test)]
        {
            retained.peak_bytes = retained.peak_bytes.max(retained.bytes);
        }
        self.bytes = capacity;
        Ok(capacity)
    }

    /// Refund only after the source storage has discarded excess capacity.
    pub(crate) fn release_spare(&mut self, bytes: usize) {
        debug_assert!(bytes <= self.bytes);
        let mut retained = self
            .budget
            .retained
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        retained.bytes -= self.bytes - bytes;
        self.bytes = bytes;
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        // Admission fails on poison. Existing reservations must still release
        // their own recorded counts; no caller code runs under this lock.
        let mut retained = self
            .budget
            .retained
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        retained.bytes -= self.bytes;
        retained.files -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The errors of a full budget, by bytes or by files, are exhaustion; other resource limits
    // and other errors are not, whatever their text.
    #[test]
    fn exhaustion_is_the_bytes_or_the_files_of_the_budget() {
        let budget = Arc::new(CaptureBudget::new(10, 2));
        let _first = budget.reserve(6).unwrap();
        let bytes = budget.reserve(5).unwrap_err();
        let mut second = budget.reserve(1).unwrap();
        let files = budget.reserve(0).unwrap_err();
        let capacity = second.reserve_capacity(5, 5).unwrap_err();
        for error in [bytes, files, capacity] {
            assert!(is_exhausted(&error), "{error}");
        }
        for error in [
            exceeded("source bytes", 10, (0, 0)),
            exceeded("snapshot files", 2, (0, 0)),
            exceeded("discovery metadata bytes", 10, (0, 0)),
            GrimoireCssError::InvalidInput("captured files exceeds 2".into()),
        ] {
            assert!(!is_exhausted(&error), "{error}");
        }
    }
}
