//! Process-wide session/event admission; a new root never resets the budget.
use super::GrimoireCssError;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};
static ROOTS: AtomicUsize = AtomicUsize::new(0);
static EVENTS: AtomicUsize = AtomicUsize::new(0);
fn reserve(counter: &AtomicUsize, maximum: usize) -> bool {
    counter
        .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
            used.checked_add(1).filter(|&next| next <= maximum)
        })
        .is_ok()
}
pub(crate) struct RootPermit;
impl RootPermit {
    pub(crate) fn acquire() -> Result<Self, GrimoireCssError> {
        if reserve(&ROOTS, 4) {
            Ok(Self)
        } else {
            Err(GrimoireCssError::ServerBusy)
        }
    }
}
impl Drop for RootPermit {
    fn drop(&mut self) {
        ROOTS.fetch_sub(1, Ordering::AcqRel);
    }
}
pub(crate) struct PendingPaths {
    paths: Vec<PathBuf>,
    limit: usize,
}
impl PendingPaths {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            paths: Vec::new(),
            limit,
        }
    }
    pub(crate) fn as_slice(&self) -> &[PathBuf] {
        &self.paths
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }
    pub(crate) fn insert(&mut self, path: PathBuf) -> bool {
        if self.paths.contains(&path) {
            return true;
        }
        if self.paths.len() == self.limit || !reserve(&EVENTS, 1024) {
            return false;
        }
        self.paths.push(path);
        true
    }
    pub(crate) fn clear(&mut self) {
        EVENTS.fetch_sub(self.paths.len(), Ordering::AcqRel);
        self.paths.clear();
    }
}
impl Drop for PendingPaths {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "process-global event boundary; run alone to avoid unrelated dirty test sessions"]
    fn pending_events_are_shared_across_roots_and_release_on_clear_or_drop() {
        assert_eq!(EVENTS.load(Ordering::Acquire), 0);
        let mut a = PendingPaths::new(1024);
        let mut b = PendingPaths::new(1024);
        for index in 0..512 {
            assert!(a.insert(format!("a{index}").into()));
        }
        for index in 0..512 {
            assert!(b.insert(format!("b{index}").into()));
        }
        assert!(a.insert("a0".into())); // coalesced, no extra charge
        assert!(!b.insert("overflow".into()));
        a.clear();
        assert!(b.insert("next".into()));
        drop(b);
        assert_eq!(EVENTS.load(Ordering::Acquire), 0);
        for index in 0..1024 {
            assert!(a.insert(format!("c{index}").into()));
        }
        assert!(!a.insert("over".into()));
        drop(a);
        assert_eq!(EVENTS.load(Ordering::Acquire), 0);
    }
}
