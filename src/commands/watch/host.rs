//! Foreground watch loop. Engine and signal ownership remain separate.
use crate::core::{
    GrimoireCssError,
    build_session::{BuildReport, BuildSession, Cancellation, SessionOptions},
};
use std::{
    path::Path,
    time::{Duration, Instant},
};

#[cfg(all(target_os = "macos", feature = "native-watch"))]
#[path = "native.rs"]
mod native;

const POLL_INTERVAL: Duration = Duration::from_millis(250);
const RECONCILE_INTERVAL: Duration = Duration::from_secs(30);

pub(crate) const HELP: &str = "\
Usage: grimoire_css build --watch [--poll]
Uses filesystem events when available and falls back to polling.
Use --poll to force polling every 250 ms. GRIMOIRE_CSS_WATCH_POLL=1 also works.
Reconciles content every 30 s. Ctrl-C exits.
";

enum Watch {
    Poll,
    #[cfg(all(target_os = "macos", feature = "native-watch"))]
    Native(native::NativeWatch),
}

impl Watch {
    fn start(_root: &Path, force_poll: bool) -> Self {
        if force_poll
            || std::env::var_os("GRIMOIRE_CSS_WATCH_POLL").as_deref() == Some("1".as_ref())
        {
            eprintln!("watch: polling every 250 ms (requested)");
            return Self::Poll;
        }
        #[cfg(all(target_os = "macos", feature = "native-watch"))]
        match native::NativeWatch::start(_root) {
            Ok(watch) => return Self::Native(watch),
            Err(error) => {
                eprintln!("watch: native watcher unavailable ({error}); polling every 250 ms")
            }
        }
        Self::Poll
    }

    fn wait(&mut self, _cancel: &Cancellation, _deadline: Instant) -> bool {
        match self {
            Self::Poll => {
                // No queued ticks. The next interval starts after previous work.
                std::thread::sleep(POLL_INTERVAL);
                false
            }
            #[cfg(all(target_os = "macos", feature = "native-watch"))]
            Self::Native(watch) => match watch.wait(_cancel, _deadline) {
                native::Wake::Refresh => false,
                native::Wake::Rescan => true,
                native::Wake::Fallback => {
                    eprintln!("watch: native watcher lost; polling every 250 ms");
                    *self = Self::Poll;
                    true
                }
            },
        }
    }
}

struct SignalRegistration(signal_hook::SigId);
impl Drop for SignalRegistration {
    fn drop(&mut self) {
        signal_hook::low_level::unregister(self.0);
    }
}

pub(crate) fn run_cli(args: &[String]) -> Result<(), GrimoireCssError> {
    if args.get(1).map(String::as_str) != Some("build") {
        return Err(GrimoireCssError::InvalidInput(
            "--watch requires build".into(),
        ));
    }
    let mut force_poll = false;
    for arg in &args[2..] {
        match arg.as_str() {
            "--watch" => {}
            "--poll" => force_poll = true,
            _ => {
                return Err(GrimoireCssError::InvalidInput(
                    "watch accepts only --watch and --poll".into(),
                ));
            }
        }
    }
    let root = std::env::current_dir()?;
    let cancel = Cancellation::default();
    // Safe flag registration performs no allocation or engine work in the handler.
    // Installed only by this foreground CLI, never by BuildSession.
    let _signal = SignalRegistration(signal_hook::flag::register(
        signal_hook::consts::SIGINT,
        cancel.signal_flag(),
    )?);
    run(&root, &cancel, force_poll)
}

fn completed(report: &BuildReport, reconciliation: bool) {
    for diagnostic in &report.diagnostics {
        if let crate::core::build_session::SessionDiagnostic::Message(message) = diagnostic {
            eprintln!("watch: {message}");
        }
    }
    eprintln!(
        "watch: {} snapshot {} ({} changed, {} removed)",
        if reconciliation {
            "reconciled"
        } else {
            "built"
        },
        report.snapshot_id,
        report.changed_artifacts.len(),
        report.removed_artifacts.len()
    );
}

fn recovery_required(error: &GrimoireCssError) -> bool {
    matches!(
        error,
        GrimoireCssError::ReconciliationRequired
            | GrimoireCssError::PublicationRecoveryRequired { .. }
    )
}

fn run(root: &Path, cancel: &Cancellation, force_poll: bool) -> Result<(), GrimoireCssError> {
    let mut session = match BuildSession::open(root, SessionOptions::default()) {
        Ok(session) => session,
        Err(_) if cancel.is_cancelled() => return Ok(()),
        Err(error) => return Err(error),
    };
    let mut watch = Watch::start(root, force_poll);
    let mut needs_reconcile = match session.build(cancel) {
        Ok(report) => {
            completed(&report, false);
            report.reconciliation_required
        }
        Err(_) if cancel.is_cancelled() => {
            session.close();
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    let mut last_reconcile = Instant::now();
    loop {
        if cancel.is_cancelled() {
            break;
        }
        if needs_reconcile {
            std::thread::sleep(POLL_INTERVAL);
        } else {
            needs_reconcile = watch.wait(cancel, last_reconcile + RECONCILE_INTERVAL);
        }
        if cancel.is_cancelled() {
            break;
        }
        let reconciliation = needs_reconcile || last_reconcile.elapsed() >= RECONCILE_INTERVAL;
        let result = if reconciliation {
            let result = session.reconcile(cancel);
            last_reconcile = Instant::now();
            result
        } else {
            match session.refresh_metadata() {
                Ok(false) => continue,
                Ok(true) => session.build(cancel),
                Err(error) => {
                    eprintln!("watch: metadata refresh failed: {error}");
                    continue;
                }
            }
        };
        if cancel.is_cancelled() {
            break;
        }
        match result {
            Ok(report) => {
                needs_reconcile = report.reconciliation_required;
                completed(&report, reconciliation);
            }
            Err(error) => {
                needs_reconcile = recovery_required(&error) || (reconciliation && needs_reconcile);
                eprintln!("watch: build failed: {error}");
            }
        }
    }
    session.close();
    Ok(())
}
