//! Test-only points where a test changes the filesystem in the middle of a build.
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

/// A point of a build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    /// The first discovery finished; no project file is captured yet.
    Discovered,
    /// A project file was read; its read is not checked yet.
    Read,
    /// The outputs are prepared; the final validation has not started.
    Validation,
}

type Hook = Box<dyn FnMut(Stage, &Path) + Send>;

static HOOKS: Mutex<Vec<(PathBuf, Hook)>> = Mutex::new(Vec::new());

/// Runs `work` with `hook` called at every point reached for a path below `root`.
#[cfg(unix)]
pub(crate) fn with_hook<R>(
    root: &Path,
    hook: impl FnMut(Stage, &Path) + Send + 'static,
    work: impl FnOnce() -> R,
) -> R {
    HOOKS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .push((root.to_owned(), Box::new(hook)));
    struct Remove(PathBuf);
    impl Drop for Remove {
        fn drop(&mut self) {
            HOOKS
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .retain(|(root, _)| *root != self.0);
        }
    }
    let _remove = Remove(root.to_owned());
    work()
}

pub(crate) fn reached(stage: Stage, path: &Path) {
    let mut hooks = HOOKS.lock().unwrap_or_else(|error| error.into_inner());
    for (root, hook) in hooks.iter_mut() {
        if path.starts_with(root) {
            hook(stage, path);
        }
    }
}
