use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    thread,
    time::Instant,
};

use notify::{Event, EventKind, RecursiveMode, Watcher};

use super::{Cancellation, POLL_INTERVAL};

const REFRESH: u8 = 1;
const RESCAN: u8 = 2;
const FALLBACK: u8 = 3;

pub(super) enum Wake {
    Refresh,
    Rescan,
    Fallback,
}

pub(super) struct NativeWatch {
    root: PathBuf,
    identity: (u64, u64),
    pending: Arc<AtomicU8>,
    // Boxed so that the watch mode enum stays small; the FSEvents watcher holds over 200 bytes.
    _watcher: Box<notify::RecommendedWatcher>,
}

impl NativeWatch {
    pub(super) fn start(root: &Path) -> notify::Result<Self> {
        let identity = root_identity(root)?;
        let pending = Arc::new(AtomicU8::new(0));
        let wake_pending = Arc::clone(&pending);
        let foreground = thread::current();
        let mut watcher = notify::recommended_watcher(move |result: notify::Result<Event>| {
            if record_event(&wake_pending, result) {
                foreground.unpark();
            }
        })?;
        watcher.watch(root, RecursiveMode::Recursive)?;
        Ok(Self {
            root: root.to_owned(),
            identity,
            pending,
            _watcher: Box::new(watcher),
        })
    }

    pub(super) fn wait(&self, cancel: &Cancellation, deadline: Instant) -> Wake {
        loop {
            // The FSEvents backend does not subscribe to WatchRoot.
            if !root_identity(&self.root).is_ok_and(|identity| identity == self.identity) {
                return Wake::Fallback;
            }
            match self.pending.swap(0, Ordering::AcqRel) {
                FALLBACK => return Wake::Fallback,
                RESCAN => return Wake::Rescan,
                REFRESH => return Wake::Refresh,
                _ => {}
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if cancel.is_cancelled() || remaining.is_zero() {
                return Wake::Refresh;
            }
            // Wake periodically for SIGINT and root replacement.
            thread::park_timeout(remaining.min(POLL_INTERVAL));
        }
    }
}

fn root_identity(root: &Path) -> std::io::Result<(u64, u64)> {
    let metadata = fs::symlink_metadata(root)?;
    Ok((metadata.dev(), metadata.ino()))
}

fn record_event(pending: &AtomicU8, result: notify::Result<Event>) -> bool {
    let signal = match result {
        Err(_) => FALLBACK,
        Ok(event) if matches!(event.info(), Some("root changed" | "mount")) => FALLBACK,
        Ok(event) if event.need_rescan() => RESCAN,
        Ok(event) if matches!(event.kind, EventKind::Access(_)) => return false,
        Ok(_) => REFRESH,
    };
    // One coalesced wake, with loss and backend failure taking priority.
    pending.fetch_max(signal, Ordering::AcqRel);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::Flag;

    #[test]
    fn later_events_cannot_hide_rescan_or_backend_loss() {
        let pending = AtomicU8::new(0);
        assert!(record_event(
            &pending,
            Ok(Event::new(EventKind::Other).set_flag(Flag::Rescan)),
        ));
        assert!(record_event(&pending, Ok(Event::new(EventKind::Any))));
        assert_eq!(pending.swap(0, Ordering::AcqRel), RESCAN);

        assert!(record_event(
            &pending,
            Err(notify::Error::generic("backend lost")),
        ));
        assert!(record_event(
            &pending,
            Ok(Event::new(EventKind::Other).set_flag(Flag::Rescan)),
        ));
        assert_eq!(pending.swap(0, Ordering::AcqRel), FALLBACK);
    }
}
