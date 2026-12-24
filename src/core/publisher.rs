//! Native per-file atomic publication with bounded reads and owned rollback.
use super::{
    GrimoireCssError, SourceFile, SourceText,
    file_tracker::{OwnedCss, OwnershipLock},
    filesystem::InputVersion,
    output_plan::{OutputLocations, OutputTarget, target_metadata},
    prepared_artifact::{OutputIdentity, PreparedArtifact},
};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::{
    collections::{HashMap, HashSet},
    fmt, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct NativeId {
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(not(unix))]
    canonical: PathBuf,
}

impl NativeId {
    fn of(path: &Path, metadata: &fs::Metadata) -> Result<Self, GrimoireCssError> {
        #[cfg(unix)]
        {
            let _ = path;
            Ok(Self {
                device: metadata.dev(),
                inode: metadata.ino(),
            })
        }
        #[cfg(not(unix))]
        {
            let _ = metadata;
            Ok(Self {
                canonical: fs::canonicalize(path)?,
            })
        }
    }
}

fn changed(path: &Path) -> GrimoireCssError {
    GrimoireCssError::SourceChanged {
        path: path.to_owned(),
    }
}

fn modified(path: &Path) -> GrimoireCssError {
    GrimoireCssError::ArtifactModified {
        path: path.to_owned(),
    }
}

fn current(path: &Path) -> Result<Option<InputVersion>, GrimoireCssError> {
    let metadata = target_metadata(path)?;
    metadata.as_ref().map(InputVersion::of).transpose()
}

struct OwnedPath {
    path: PathBuf,
    id: NativeId,
    directory: bool,
}

#[derive(Default)]
struct Workspace {
    owned: Vec<OwnedPath>,
    parents: Vec<OwnedPath>,
    retained: bool,
    committed: bool,
    next_backup: u64,
}

impl Workspace {
    fn own(&mut self, path: &Path, directory: bool) -> Result<(), GrimoireCssError> {
        self.own_metadata(path, directory, fs::symlink_metadata(path)?)
    }

    fn own_metadata(
        &mut self,
        path: &Path,
        directory: bool,
        metadata: fs::Metadata,
    ) -> Result<(), GrimoireCssError> {
        self.owned.push(OwnedPath {
            path: path.to_owned(),
            id: NativeId::of(path, &metadata)?,
            directory,
        });
        Ok(())
    }

    fn ensure_parent(&mut self, path: &Path) -> Result<fs::Metadata, GrimoireCssError> {
        match fs::metadata(path) {
            Ok(metadata) if metadata.is_dir() => return Ok(metadata),
            Ok(_) => {
                return Err(GrimoireCssError::OutputConflict {
                    path: path.to_owned(),
                    owners: None,
                });
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        self.ensure_parent(path.parent().ok_or_else(|| changed(path))?)?;
        match fs::create_dir(path) {
            Ok(()) => {
                let metadata = fs::symlink_metadata(path)?;
                self.parents.push(OwnedPath {
                    path: path.to_owned(),
                    id: NativeId::of(path, &metadata)?,
                    directory: true,
                });
                Ok(metadata)
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                let metadata = fs::metadata(path)?;
                if metadata.is_dir() {
                    Ok(metadata)
                } else {
                    Err(GrimoireCssError::OutputConflict {
                        path: path.to_owned(),
                        owners: None,
                    })
                }
            }
            Err(error) => Err(error.into()),
        }
    }

    fn area(&mut self, parent: &Path) -> Result<PathBuf, GrimoireCssError> {
        loop {
            let serial = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
            let area = parent.join(format!(".grimoire-stage-{}-{serial}", std::process::id()));
            match fs::create_dir(&area) {
                Ok(()) => {
                    self.own(&area, true)?;
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        fs::set_permissions(&area, fs::Permissions::from_mode(0o700))?;
                    }
                    return Ok(area);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    fn backup(
        &mut self,
        target: &Path,
        stage: &Path,
        expected: InputVersion,
    ) -> Result<(PathBuf, InputVersion), GrimoireCssError> {
        let area = stage.parent().expect("native stage parent");
        loop {
            let serial = self.next_backup;
            self.next_backup += 1;
            let path = area.join(format!(".grimoire-before-{serial}"));
            match fs::hard_link(target, &path) {
                Ok(()) => {
                    self.own(&path, false)?;
                    let metadata = fs::metadata(&path)?;
                    if !expected.same_payload_version(&metadata)? {
                        return Err(changed(target));
                    }
                    return Ok((path, InputVersion::of(&metadata)?));
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
}

fn remove_owned(owned: &OwnedPath) -> io::Result<()> {
    let metadata = match fs::symlink_metadata(&owned.path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let id = NativeId::of(&owned.path, &metadata)
        .map_err(|error| io::Error::other(error.to_string()))?;
    if metadata.is_symlink() || id != owned.id {
        return Err(io::Error::other(
            "Temporary path no longer belongs to publication",
        ));
    }
    if owned.directory {
        fs::remove_dir(&owned.path)
    } else {
        fs::remove_file(&owned.path)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        if self.retained {
            return;
        }
        for owned in self
            .owned
            .iter()
            .rev()
            .chain(self.parents.iter().rev().filter(|_| !self.committed))
        {
            if let Err(error) = remove_owned(owned) {
                crate::buffer::add_message(format!(
                    "Publication temporary cleanup retained {}: {error}",
                    owned.path.display()
                ));
            }
        }
    }
}

struct Slot {
    target: OutputTarget,
    stage: PathBuf,
    permissions: Option<fs::Permissions>,
}

enum BeforeImage {
    Missing,
    Existing,
    Link {
        path: PathBuf,
        version: InputVersion,
    },
    Text {
        text: Arc<SourceText>,
        permissions: fs::Permissions,
    },
}

struct Change {
    target: PathBuf,
    stage: PathBuf,
    restore: PathBuf,
    expected: Option<InputVersion>,
    before: BeforeImage,
    published: Option<InputVersion>,
    applied: bool,
    unobserved: bool,
    prepared: Option<PreparedArtifact>,
    permissions: Option<fs::Permissions>,
}

struct RecoveryState {
    changes: Vec<Change>,
    workspace: Workspace,
}

/// Retained rollback state. Explicit reconciliation never overwrites a foreign edit.
/// A session must remain fenced while `is_pending()` is true.
pub struct PublicationRecovery {
    state: Mutex<RecoveryState>,
}

impl fmt::Debug for PublicationRecovery {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PublicationRecovery")
            .field("paths", &self.paths())
            .finish()
    }
}

impl PublicationRecovery {
    pub fn paths(&self) -> Result<Vec<PathBuf>, GrimoireCssError> {
        self.state
            .lock()
            .map(|state| {
                state
                    .changes
                    .iter()
                    .filter(|change| change.applied)
                    .map(|change| change.target.clone())
                    .collect()
            })
            .map_err(|_| {
                GrimoireCssError::RuntimeError("Publication recovery lock is poisoned".into())
            })
    }

    pub fn is_pending(&self) -> bool {
        self.state.lock().map_or(true, |state| {
            state.changes.iter().any(|change| change.applied)
        })
    }

    pub fn reconcile(&self) -> Result<(), GrimoireCssError> {
        let mut state = self.state.lock().map_err(|_| {
            GrimoireCssError::RuntimeError("Publication recovery lock is poisoned".into())
        })?;
        let RecoveryState { changes, workspace } = &mut *state;
        rollback(changes, workspace)?;
        workspace.retained = false;
        // Drop owned temporary paths now; successful reconciliation releases before-images.
        state.changes.clear();
        state.workspace = Workspace::default();
        Ok(())
    }
}

fn rollback(changes: &mut [Change], workspace: &mut Workspace) -> Result<(), GrimoireCssError> {
    // Continue independent restorations, but retain every failed path for reconcile.
    let mut failure = None;
    for change in changes.iter_mut().rev().filter(|change| change.applied) {
        let result = restore(change, workspace);
        if let Err(error) = result
            && failure.is_none()
        {
            failure = Some(error);
        }
    }
    failure.map_or(Ok(()), Err)
}

fn restore(change: &mut Change, workspace: &mut Workspace) -> Result<(), GrimoireCssError> {
    if change.unobserved {
        if let Some(prepared) = &change.prepared {
            let metadata = fs::symlink_metadata(&change.target)?;
            let expected = change.published.expect("marked replacement");
            let version = InputVersion::of(&metadata)?;
            if metadata.is_symlink()
                || !expected.same_payload_version(&metadata)?
                || !equal_bytes(&change.target, prepared.text(), version)?
            {
                return Err(modified(&change.target));
            }
            change.published = Some(version);
        } else if current(&change.target)?.is_some() {
            return Err(modified(&change.target));
        }
        if let BeforeImage::Link { path, version } = &mut change.before {
            let metadata = fs::metadata(&*path)?;
            if !version.same_payload_version(&metadata)? {
                return Err(modified(path));
            }
            *version = InputVersion::of(&metadata)?;
        }
        change.unobserved = false;
    }
    if current(&change.target).map_err(|_| modified(&change.target))? != change.published {
        return Err(modified(&change.target));
    }
    match &change.before {
        BeforeImage::Missing => fs::remove_file(&change.target)?,
        BeforeImage::Existing => {
            return Err(GrimoireCssError::RuntimeError(
                "Published artifact has no prepared before-image".into(),
            ));
        }
        BeforeImage::Link { path, version } => {
            if current(path)? != Some(*version) {
                return Err(modified(path));
            }
            fs::rename(path, &change.target)?;
        }
        BeforeImage::Text { text, permissions } => {
            match fs::symlink_metadata(&change.restore) {
                Ok(_) => {
                    let owned = workspace
                        .owned
                        .iter()
                        .rev()
                        .find(|owned| owned.path == change.restore)
                        .ok_or_else(|| modified(&change.restore))?;
                    remove_owned(owned)?;
                    workspace.owned.retain(|owned| owned.path != change.restore);
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
            let mut file = fs::File::create_new(&change.restore)?;
            workspace.own(&change.restore, false)?;
            file.write_all(text.as_bytes())?;
            file.flush()?;
            fs::set_permissions(&change.restore, permissions.clone())?;
            fs::rename(&change.restore, &change.target)?;
        }
    }
    change.published = None;
    change.applied = false;
    Ok(())
}

/// Compare bytes without retaining an unbounded old-output buffer.
fn equal_bytes(path: &Path, text: &str, expected: InputVersion) -> Result<bool, GrimoireCssError> {
    let mut file = fs::File::open(path)?;
    if InputVersion::of(&file.metadata()?)? != expected {
        return Err(changed(path));
    }
    let mut buffer = [0u8; 8192];
    let mut offset = 0;
    let equal = loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break offset == text.len();
        }
        if text.as_bytes().get(offset..offset + count) != Some(&buffer[..count]) {
            break false;
        }
        offset += count;
    };
    if InputVersion::of(&file.metadata()?)? != expected || current(path)? != Some(expected) {
        return Err(changed(path));
    }
    Ok(equal)
}

fn unchanged(
    slot: &Slot,
    artifact: &PreparedArtifact,
    originals: &HashMap<PathBuf, Arc<SourceFile>>,
) -> Result<bool, GrimoireCssError> {
    if let Some(text) = originals
        .get(&slot.target.path)
        .and_then(|source| source.content())
    {
        Ok(text.as_str() == artifact.text())
    } else if let Some(version) = slot.target.version {
        if fs::metadata(&slot.target.canonical)?.len() == artifact.text().len() as u64 {
            equal_bytes(&slot.target.canonical, artifact.text(), version)
        } else {
            Ok(false)
        }
    } else {
        Ok(false)
    }
}

fn replacement(
    slot: Slot,
    artifact: PreparedArtifact,
    originals: &HashMap<PathBuf, Arc<SourceFile>>,
) -> Change {
    let before = if let Some(text) = originals
        .get(&slot.target.path)
        .and_then(|source| source.content())
    {
        BeforeImage::Text {
            text: text.clone(),
            permissions: slot
                .permissions
                .clone()
                .expect("captured regular critical output"),
        }
    } else if slot.target.version.is_some() {
        BeforeImage::Existing
    } else {
        BeforeImage::Missing
    };
    Change {
        target: slot.target.canonical,
        restore: slot.stage.clone(),
        stage: slot.stage,
        expected: slot.target.version,
        before,
        published: None,
        applied: false,
        unobserved: false,
        prepared: Some(artifact),
        permissions: slot.permissions,
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum PublicationEvent {
    #[cfg(test)]
    Validated,
    Reserved,
    Staged,
    BeforeReplace,
    Renamed,
    AfterReplace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PublicationKind {
    Changed,
    Unchanged,
    Removed,
}

#[derive(Clone, Debug)]
pub(crate) struct PublishedArtifact {
    pub(crate) identity: Arc<OutputIdentity>,
    pub(crate) kind: PublicationKind,
    pub(crate) owned_css: bool,
}

impl std::ops::Deref for PublishedArtifact {
    type Target = OutputIdentity;
    fn deref(&self) -> &Self::Target {
        &self.identity
    }
}

#[derive(Clone, Default, Debug)]
pub(crate) struct PublicationReport {
    pub(crate) artifacts: Vec<PublishedArtifact>,
}
impl PublicationReport {
    pub(crate) fn version(&self, canonical: &Path) -> Option<InputVersion> {
        self.artifacts
            .binary_search_by(|entry| entry.path.as_path().cmp(canonical))
            .ok()
            .and_then(|index| self.artifacts[index].version)
    }
}

trait ReportSink {
    type Output;
    fn target(&mut self, target: &OutputTarget);
    fn classify(&mut self, path: &Path, kind: PublicationKind);
    fn finish(self, changes: &[Change]) -> Self::Output;
}
struct NoReport;
impl ReportSink for NoReport {
    type Output = ();
    #[inline(always)]
    fn target(&mut self, _: &OutputTarget) {}
    #[inline(always)]
    fn classify(&mut self, _: &Path, _: PublicationKind) {}
    #[inline(always)]
    fn finish(self, _: &[Change]) {}
}
#[derive(Default)]
struct DetailedReport(std::collections::BTreeMap<PathBuf, (Option<InputVersion>, PublicationKind)>);
impl ReportSink for DetailedReport {
    type Output = PublicationReport;
    fn target(&mut self, target: &OutputTarget) {
        self.0.insert(
            target.canonical.clone(),
            (target.version, PublicationKind::Unchanged),
        );
    }
    fn classify(&mut self, path: &Path, kind: PublicationKind) {
        if let Some(value) = self.0.get_mut(path) {
            value.1 = kind;
        }
    }
    fn finish(mut self, changes: &[Change]) -> PublicationReport {
        for change in changes {
            if let Some(value) = self.0.get_mut(&change.target) {
                value.0 = change.published;
            }
        }
        PublicationReport {
            artifacts: self
                .0
                .into_iter()
                .filter_map(|(path, (version, kind))| {
                    (version.is_some() || kind != PublicationKind::Unchanged).then_some(
                        PublishedArtifact {
                            identity: Arc::new(OutputIdentity { path, version }),
                            kind,
                            owned_css: false,
                        },
                    )
                })
                .collect(),
        }
    }
}

#[cfg(test)]
type SessionEvents = Box<dyn FnMut(PublicationEvent, usize, &[PathBuf])>;
#[cfg(test)]
std::thread_local! {
    static SESSION_EVENTS: std::cell::RefCell<Option<SessionEvents>> = const { std::cell::RefCell::new(None) };
}
#[cfg(test)]
pub(crate) fn with_session_events<R>(
    observer: impl FnMut(PublicationEvent, usize, &[PathBuf]) + 'static,
    work: impl FnOnce() -> R,
) -> R {
    SESSION_EVENTS.with(|slot| {
        let mut slot = slot.borrow_mut();
        assert!(slot.is_none(), "nested session observer");
        *slot = Some(Box::new(observer));
    });
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            SESSION_EVENTS.with(|slot| {
                slot.borrow_mut().take();
            });
        }
    }
    let _reset = Reset;
    work()
}
fn session_event(event: PublicationEvent, index: usize, paths: &[PathBuf]) {
    #[cfg(test)]
    SESSION_EVENTS.with(|slot| {
        if let Some(observer) = slot.borrow_mut().as_mut() {
            observer(event, index, paths);
        }
    });
    #[cfg(not(test))]
    let _ = (event, index, paths);
}

#[cfg(test)]
pub(crate) fn session_validation_finished() {
    session_event(PublicationEvent::Validated, 0, &[]);
}

#[derive(Clone, Copy)]
pub(crate) struct SessionPublication<'a> {
    pub(crate) previous: Option<&'a PublicationReport>,
    pub(crate) cancel: &'a super::cancellation::BuildCancellation,
    pub(crate) restored: &'a Mutex<Vec<(PathBuf, InputVersion)>>,
    pub(crate) skipped_css: &'a [PublishedArtifact],
}

pub(crate) fn publish_session(
    artifacts: Vec<PreparedArtifact>,
    targets: Vec<OutputTarget>,
    originals: &HashMap<PathBuf, Arc<SourceFile>>,
    lock: Option<&OwnershipLock>,
    css_paths: &HashSet<PathBuf>,
    validate: impl FnOnce(&[PathBuf]) -> Result<(), GrimoireCssError>,
    session: Option<SessionPublication<'_>>,
) -> Result<PublicationReport, GrimoireCssError> {
    // Only the session owns these exact immutable payload/accepted-version pairs.
    // A lock transaction still needs the complete active CSS ownership set.
    let mut skipped = Vec::new();
    let (artifacts, targets) = if cfg!(unix) && (lock.is_none() || session.is_some()) {
        let mut targets: HashMap<_, _> = targets
            .into_iter()
            .map(|target| (target.path.clone(), target))
            .collect();
        let mut pending = Vec::new();
        for artifact in artifacts {
            let accepted = artifact.accepted.as_ref().filter(|identity| {
                targets.get(&artifact.path).is_some_and(|target| {
                    identity.path == target.canonical
                        && identity.version.is_some()
                        && identity.version == target.version
                })
            });
            if let Some(identity) = accepted {
                skipped.push(PublishedArtifact {
                    identity: identity.clone(),
                    kind: PublicationKind::Unchanged,
                    owned_css: false,
                });
                targets.remove(&artifact.path);
            } else {
                pending.push(artifact);
            }
        }
        (pending, targets.into_values().collect())
    } else {
        (artifacts, targets)
    };
    let effective = session.as_ref().map(|s| SessionPublication {
        previous: s.previous,
        cancel: s.cancel,
        restored: s.restored,
        skipped_css: &skipped,
    });
    let mut report = publish_transaction(
        artifacts,
        targets,
        originals,
        lock,
        css_paths,
        validate,
        (session_event, DetailedReport::default(), effective.as_ref()),
    )?;
    report.artifacts.extend(skipped);
    report
        .artifacts
        .sort_unstable_by(|a, b| a.path.cmp(&b.path));
    let mut previous = session
        .as_ref()
        .and_then(|s| s.previous)
        .into_iter()
        .flat_map(|p| p.artifacts.iter())
        .peekable();
    for artifact in &mut report.artifacts {
        while previous.peek().is_some_and(|old| old.path < artifact.path) {
            previous.next();
        }
        let inherited = previous.peek().filter(|old| old.path == artifact.path);
        artifact.owned_css = artifact.kind != PublicationKind::Removed
            && css_paths.contains(&artifact.path)
            && (artifact.kind == PublicationKind::Changed
                || inherited.is_some_and(|old| old.owned_css && old.version == artifact.version));
    }
    Ok(report)
}

pub(crate) fn publish(
    artifacts: Vec<PreparedArtifact>,
    targets: Vec<OutputTarget>,
    originals: &HashMap<PathBuf, Arc<SourceFile>>,
    validate: impl FnOnce(&[PathBuf]) -> Result<(), GrimoireCssError>,
) -> Result<(), GrimoireCssError> {
    publish_with(artifacts, targets, originals, validate, |_, _, _| {})
}

pub(crate) fn publish_with(
    artifacts: Vec<PreparedArtifact>,
    targets: Vec<OutputTarget>,
    originals: &HashMap<PathBuf, Arc<SourceFile>>,
    validate: impl FnOnce(&[PathBuf]) -> Result<(), GrimoireCssError>,
    event: impl FnMut(PublicationEvent, usize, &[PathBuf]),
) -> Result<(), GrimoireCssError> {
    publish_transaction(
        artifacts,
        targets,
        originals,
        None,
        &HashSet::new(),
        validate,
        (event, NoReport, None),
    )
}

pub(crate) fn publish_locked(
    artifacts: Vec<PreparedArtifact>,
    targets: Vec<OutputTarget>,
    originals: &HashMap<PathBuf, Arc<SourceFile>>,
    lock: &OwnershipLock,
    css_paths: &HashSet<PathBuf>,
    validate: impl FnOnce(&[PathBuf]) -> Result<(), GrimoireCssError>,
) -> Result<bool, GrimoireCssError> {
    let mut changed = false;
    publish_transaction(
        artifacts,
        targets,
        originals,
        Some(lock),
        css_paths,
        validate,
        (
            |event, _, _| changed |= matches!(event, PublicationEvent::AfterReplace),
            NoReport,
            None,
        ),
    )?;
    Ok(changed)
}

fn publish_transaction<R: ReportSink>(
    artifacts: Vec<PreparedArtifact>,
    mut targets: Vec<OutputTarget>,
    originals: &HashMap<PathBuf, Arc<SourceFile>>,
    lock: Option<&OwnershipLock>,
    css_paths: &HashSet<PathBuf>,
    validate: impl FnOnce(&[PathBuf]) -> Result<(), GrimoireCssError>,
    observer: (
        impl FnMut(PublicationEvent, usize, &[PathBuf]),
        R,
        Option<&SessionPublication<'_>>,
    ),
) -> Result<R::Output, GrimoireCssError> {
    let (mut event, mut report, session) = observer;
    targets.sort_unstable_by(|left, right| left.canonical.cmp(&right.canonical));
    let mut workspace = Workspace::default();
    let mut areas = HashMap::new();
    let mut slots = HashMap::new();
    let mut stage_dirs = Vec::new();
    // All native slots precede every staged payload write.
    for target in targets {
        report.target(&target);
        let parent = target
            .canonical
            .parent()
            .ok_or_else(|| changed(&target.path))?;
        let metadata = workspace.ensure_parent(parent)?;
        let id = NativeId::of(parent, &metadata)?;
        let area = match areas.get(&id) {
            Some(area) => PathBuf::clone(area),
            None => {
                let area = workspace.area(parent)?;
                stage_dirs.push(area.clone());
                areas.insert(id, area.clone());
                area
            }
        };
        let name = target
            .canonical
            .file_name()
            .ok_or_else(|| changed(&target.path))?;
        let stage = area.join(name);
        match fs::File::create_new(&stage) {
            Ok(file) => workspace.own_metadata(&stage, false, file.metadata()?)?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                return Err(GrimoireCssError::OutputConflict {
                    path: target.path,
                    owners: None,
                });
            }
            Err(error) => return Err(error.into()),
        }
        slots.insert(
            target.path.clone(),
            Slot {
                target,
                stage,
                permissions: None,
            },
        );
    }
    let mut locations = OutputLocations::default();
    for slot in slots.values_mut() {
        let (canonical, metadata) = locations.observe_known(
            &slot.target.path,
            &slot.target.canonical,
            slot.target.version,
        )?;
        if canonical != slot.target.canonical
            || metadata.as_ref().map(InputVersion::of).transpose()? != slot.target.version
        {
            return Err(changed(&slot.target.path));
        }
        slot.permissions = metadata.map(|metadata| metadata.permissions());
    }
    event(PublicationEvent::Reserved, 0, &stage_dirs);
    let mut changes = Vec::new();
    let mut owned_css = Vec::new();
    let mut active_css = HashSet::new();
    if let Some(lock) = lock {
        for skipped in session
            .into_iter()
            .flat_map(|s| s.skipped_css.iter())
            .filter(|a| css_paths.contains(&a.path))
        {
            active_css.insert(skipped.path.clone());
            if let Some(owned) = lock.inherited(&skipped.path) {
                owned_css.push((skipped.path.clone(), owned));
            }
        }
    }
    // Classification and bounded lock preparation precede every payload write.
    for artifact in artifacts {
        let slot =
            slots
                .remove(&artifact.path)
                .ok_or_else(|| GrimoireCssError::OutputConflict {
                    path: artifact.path.clone(),
                    owners: None,
                })?;
        let equal = unchanged(&slot, &artifact, originals)?;
        if lock.is_some() && css_paths.contains(&slot.target.canonical) {
            active_css.insert(slot.target.canonical.clone());
            if !equal {
                owned_css.push((
                    slot.target.canonical.clone(),
                    OwnedCss::prepared(&slot.target.canonical, &slot.stage, artifact.text())?,
                ));
            } else if let Some(owned) = lock.and_then(|lock| lock.inherited(&slot.target.canonical))
            {
                owned_css.push((slot.target.canonical.clone(), owned));
            }
        }
        if !equal {
            report.classify(&slot.target.canonical, PublicationKind::Changed);
            changes.push(replacement(slot, artifact, originals));
        }
    }
    if let Some(lock) = lock {
        let canonical_keys: HashMap<_, _> = slots
            .iter()
            .map(|(key, slot)| (slot.target.canonical.clone(), key.clone()))
            .collect();
        for path in lock.paths().filter(|path| !active_css.contains(*path)) {
            let key = canonical_keys.get(path).ok_or_else(|| modified(path))?;
            let slot = slots.remove(key).expect("stale output slot");
            report.classify(&slot.target.canonical, PublicationKind::Removed);
            changes.push(Change {
                target: slot.target.canonical,
                restore: slot.stage.clone(),
                stage: slot.stage,
                expected: slot.target.version,
                before: BeforeImage::Existing,
                published: None,
                applied: false,
                unobserved: false,
                prepared: None,
                permissions: None,
            });
        }
        let artifact = lock.prepare(owned_css)?;
        let key = canonical_keys
            .get(&lock.path)
            .ok_or_else(|| modified(&lock.path))?;
        let slot = slots.remove(key).expect("lock slot");
        if !unchanged(&slot, &artifact, originals)? {
            report.classify(&slot.target.canonical, PublicationKind::Changed);
            changes.push(replacement(slot, artifact, originals));
        }
    }
    if let Some(previous) = session.and_then(|s| s.previous) {
        for old in previous
            .artifacts
            .iter()
            .filter(|old| old.owned_css && !css_paths.contains(&old.path))
        {
            // A persistent lock may already have scheduled this same deletion.
            if changes.iter().any(|change| change.target == old.path) {
                continue;
            }
            let key = slots
                .iter()
                .find(|(_, slot)| slot.target.canonical == old.path)
                .map(|(key, _)| key.clone())
                .ok_or_else(|| modified(&old.path))?;
            let slot = slots.remove(&key).expect("session stale slot");
            if slot.target.version != old.version || old.version.is_none() {
                return Err(modified(&old.path));
            }
            report.classify(&old.path, PublicationKind::Removed);
            changes.push(Change {
                target: slot.target.canonical,
                restore: slot.stage.clone(),
                stage: slot.stage,
                expected: slot.target.version,
                before: BeforeImage::Existing,
                published: None,
                applied: false,
                unobserved: false,
                prepared: None,
                permissions: None,
            });
        }
    }
    for change in &changes {
        if let Some(artifact) = &change.prepared {
            let mut file = fs::OpenOptions::new().write(true).open(&change.stage)?;
            file.write_all(artifact.text().as_bytes())?;
            file.flush()?;
            if let Some(permissions) = &change.permissions {
                fs::set_permissions(&change.stage, permissions.clone())?;
            }
        }
    }
    changes.sort_unstable_by(|left, right| left.target.cmp(&right.target));
    event(PublicationEvent::Staged, 0, &stage_dirs);
    validate(&stage_dirs)?;
    if let Some(lock) = lock {
        lock.validate()?;
    }
    // Backups follow source validation: linking a non-input output changes ctime.
    for change in &mut changes {
        if current(&change.target)? != change.expected {
            return Err(changed(&change.target));
        }
        if matches!(change.before, BeforeImage::Existing) {
            let (path, version) = workspace.backup(
                &change.target,
                &change.stage,
                change.expected.expect("existing target"),
            )?;
            change.before = BeforeImage::Link { path, version };
            change.expected = Some(version);
        }
    }
    for index in 0..changes.len() {
        event(PublicationEvent::BeforeReplace, index, &stage_dirs);
        let result = (|| {
            let change = &mut changes[index];
            if current(&change.target)? != change.expected {
                return Err(changed(&change.target));
            }
            if change.prepared.is_some() {
                let staged = InputVersion::of(&fs::metadata(&change.stage)?)?;
                fs::rename(&change.stage, &change.target)?;
                // Mark before any fallible observation: None is a committed deletion.
                change.published = Some(staged);
                change.applied = true;
                change.unobserved = true;
                event(PublicationEvent::Renamed, index, &stage_dirs);
                change.published =
                    Some(current(&change.target)?.ok_or_else(|| modified(&change.target))?);
            } else {
                fs::remove_file(&change.target)?;
                change.applied = true;
                change.unobserved = true;
                event(PublicationEvent::Renamed, index, &stage_dirs);
                if current(&change.target)?.is_some() {
                    return Err(modified(&change.target));
                }
            }
            if let BeforeImage::Link { path, version } = &mut change.before {
                let metadata = fs::metadata(&*path)?;
                if !version.same_payload_version(&metadata)? {
                    return Err(modified(path));
                }
                *version = InputVersion::of(&metadata)?;
            }
            change.unobserved = false;
            event(PublicationEvent::AfterReplace, index, &stage_dirs);
            if let Some(session) = session {
                session.cancel.check_caller()?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            if rollback(&mut changes, &mut workspace).is_err() {
                workspace.retained = true;
                changes.retain(|change| change.applied);
                return Err(GrimoireCssError::PublicationRecoveryRequired {
                    recovery: Arc::new(PublicationRecovery {
                        state: Mutex::new(RecoveryState { changes, workspace }),
                    }),
                });
            }
            // Successful rollback restored verified before-images. Drop backup links
            // before observing their final ctime; this proof is scoped to this attempt.
            drop(workspace);
            if let Some(session) = session
                && let Some(previous) = session.previous
            {
                for old in previous.artifacts.iter().filter(|old| old.owned_css) {
                    if !changes.iter().any(|change| {
                        change.target == old.path
                            && matches!(change.before, BeforeImage::Link { .. })
                    }) {
                        continue;
                    }
                    let Ok(metadata) = fs::symlink_metadata(&old.path) else {
                        continue;
                    };
                    // Failed proof never grants ownership of a newly observed target.
                    if metadata.is_symlink()
                        || !old
                            .version
                            .is_some_and(|v| v.same_payload_version(&metadata).unwrap_or(false))
                    {
                        continue;
                    }
                    session
                        .restored
                        .lock()
                        .expect("rollback proof lock")
                        .push((old.path.clone(), InputVersion::of(&metadata)?));
                }
            }
            return Err(error);
        }
    }
    workspace.committed = true;
    Ok(report.finish(&changes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{
        output_plan::{OutputOwner, OutputPlan},
        source_store::SourceStore,
    };
    use tempfile::tempdir;

    #[cfg(unix)]
    #[test]
    fn accepted_payload_skip_still_validates_and_foreign_edits_are_restored() {
        let root = tempdir().unwrap();
        let base = fs::canonicalize(root.path()).unwrap();
        let path = base.join("out.css");
        let mut artifact = PreparedArtifact::generated(path.clone(), "EXPECTED".into()).unwrap();
        let publish = |artifact: PreparedArtifact| {
            publish_session(
                vec![artifact],
                plan(&base, std::slice::from_ref(&path)),
                &HashMap::new(),
                None,
                &HashSet::new(),
                |_| Ok(()),
                None,
            )
        };
        let first = publish(artifact.clone()).unwrap();
        artifact.accepted = Some(first.artifacts[0].identity.clone());
        let version = first.version(&path);
        let mut validated = false;
        let result = publish_session(
            vec![artifact.clone()],
            plan(&base, std::slice::from_ref(&path)),
            &HashMap::new(),
            None,
            &HashSet::new(),
            |areas| {
                validated = true;
                assert!(
                    areas.is_empty(),
                    "accepted unchanged output needs no staging area"
                );
                Err(changed(&path))
            },
            None,
        );
        assert!(validated && matches!(result, Err(GrimoireCssError::SourceChanged { .. })));
        assert_eq!(current(&path).unwrap(), version);
        assert_eq!(fs::read_to_string(&path).unwrap(), "EXPECTED");
        let unchanged = publish(artifact.clone()).unwrap();
        assert_eq!(unchanged.artifacts[0].kind, PublicationKind::Unchanged);
        assert_eq!(unchanged.version(&path), version);
        fs::write(&path, "FOREIGN!").unwrap();
        let restored = publish(artifact).unwrap();
        assert_eq!(restored.artifacts[0].kind, PublicationKind::Changed);
        assert_eq!(fs::read_to_string(&path).unwrap(), "EXPECTED");
    }

    #[test]
    fn detailed_report_classifies_actual_changes_and_keeps_commit_observations() {
        let root = tempdir().unwrap();
        let base = fs::canonicalize(root.path()).unwrap();
        let a = base.join("a.css");
        let b = base.join("b.css");
        let unused = base.join("unused.css");
        fs::write(&a, "same").unwrap();
        let report = publish_session(
            vec![
                PreparedArtifact::generated(a.clone(), "same".into()).unwrap(),
                PreparedArtifact::generated(b.clone(), "new".into()).unwrap(),
            ],
            plan(&base, &[a.clone(), b.clone(), unused.clone()]),
            &HashMap::new(),
            None,
            &HashSet::new(),
            |_| Ok(()),
            None,
        )
        .unwrap();
        assert_eq!(report.artifacts.len(), 2);
        assert_eq!(
            report
                .artifacts
                .iter()
                .find(|entry| entry.path == a)
                .unwrap()
                .kind,
            PublicationKind::Unchanged
        );
        assert_eq!(
            report
                .artifacts
                .iter()
                .find(|entry| entry.path == b)
                .unwrap()
                .kind,
            PublicationKind::Changed
        );
        assert!(report.version(&unused).is_none());
        assert!(!unused.exists());
        for entry in &report.artifacts {
            assert_eq!(
                entry.version,
                Some(InputVersion::of(&fs::metadata(&entry.path).unwrap()).unwrap())
            );
        }
        let report = publish_transaction(
            vec![PreparedArtifact::generated(b.clone(), "owned".into()).unwrap()],
            plan(&base, std::slice::from_ref(&b)),
            &HashMap::new(),
            None,
            &HashSet::new(),
            |_| Ok(()),
            (
                |event: PublicationEvent, _: usize, _: &[PathBuf]| {
                    if matches!(event, PublicationEvent::AfterReplace) {
                        fs::write(&b, "FOREIGN AFTER OBSERVATION").unwrap();
                    }
                },
                DetailedReport::default(),
                None,
            ),
        )
        .unwrap();
        assert_ne!(
            report.version(&b),
            Some(InputVersion::of(&fs::metadata(&b).unwrap()).unwrap())
        );
        assert_eq!(fs::read_to_string(&b).unwrap(), "FOREIGN AFTER OBSERVATION");
    }

    #[test]
    fn detailed_report_preserves_error_and_old_bytes_after_real_rollback() {
        let root = tempdir().unwrap();
        let base = fs::canonicalize(root.path()).unwrap();
        let a = base.join("a.css");
        let b = base.join("b.css");
        fs::write(&a, "OLD A").unwrap();
        fs::write(&b, "OLD B").unwrap();
        let result = publish_transaction(
            payloads(&[a.clone(), b.clone()]),
            plan(&base, &[a.clone(), b.clone()]),
            &HashMap::new(),
            None,
            &HashSet::new(),
            |_| Ok(()),
            (
                |event: PublicationEvent, index: usize, areas: &[PathBuf]| {
                    if matches!(event, PublicationEvent::BeforeReplace) && index == 1 {
                        let stage = areas
                            .iter()
                            .map(|area| area.join("b.css"))
                            .find(|p| p.exists())
                            .unwrap();
                        fs::remove_file(stage).unwrap();
                    }
                },
                DetailedReport::default(),
                None,
            ),
        );
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(a).unwrap(), "OLD A");
        assert_eq!(fs::read_to_string(b).unwrap(), "OLD B");
    }

    fn plan(root: &Path, paths: &[PathBuf]) -> Vec<OutputTarget> {
        let store = SourceStore::new(root);
        let mut plan = OutputPlan::new();
        for (rank, path) in paths.iter().enumerate() {
            plan.claim(path, OutputOwner::Bundle(rank), &store).unwrap();
        }
        plan.targets()
    }

    fn payloads(paths: &[PathBuf]) -> Vec<PreparedArtifact> {
        paths
            .iter()
            .map(|path| {
                PreparedArtifact::generated(
                    path.clone(),
                    format!("new:{}", path.file_name().unwrap().to_string_lossy()),
                )
            })
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn unchanged_bytes_preserve_full_native_file_version_and_changed_bytes_replace() {
        let root = tempdir().unwrap();
        let path = root.path().join("out.css");
        fs::write(&path, "same").unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
        let version = current(&path).unwrap();
        publish(
            vec![PreparedArtifact::generated(path.clone(), "same".into()).unwrap()],
            plan(root.path(), std::slice::from_ref(&path)),
            &HashMap::new(),
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(
            current(&path).unwrap(),
            version,
            "no link, truncate, rewrite or replacement for equal bytes"
        );
        publish(
            vec![PreparedArtifact::generated(path.clone(), "new".into()).unwrap()],
            plan(root.path(), std::slice::from_ref(&path)),
            &HashMap::new(),
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(
            fs::read_dir(root.path()).unwrap().count(),
            1,
            "private stage area was removed"
        );
    }

    #[cfg(unix)]
    #[test]
    fn native_missing_names_detect_case_unicode_and_parent_alias_collisions() {
        use std::os::unix::fs::symlink;
        for (left, right) in [("Case.css", "case.css"), ("é.css", "e\u{301}.css")] {
            let root = tempdir().unwrap();
            let probe = root.path().join("probe");
            fs::create_dir(&probe).unwrap();
            fs::File::create_new(probe.join(left)).unwrap();
            let aliases = match fs::File::create_new(probe.join(right)) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => true,
                Ok(_) => false,
                Err(error) => panic!("native oracle: {error}"),
            };
            let output = root.path().join("Out");
            fs::create_dir(&output).unwrap();
            symlink("Out", root.path().join("alias")).unwrap();
            let paths = [output.join(left), root.path().join("alias").join(right)];
            let result = publish(
                payloads(&paths),
                plan(root.path(), &paths),
                &HashMap::new(),
                |_| Ok(()),
            );
            if aliases {
                assert!(
                    matches!(result, Err(GrimoireCssError::OutputConflict { .. })),
                    "{left}/{right}: {result:?}"
                );
                assert_eq!(
                    fs::read_dir(&output).unwrap().count(),
                    0,
                    "native collision before any payload write"
                );
            } else {
                result.unwrap();
                assert_eq!(fs::read_dir(&output).unwrap().count(), 2);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn native_long_non_utf_names_and_file_ancestor_conflicts() {
        use std::os::unix::ffi::OsStringExt;
        let root = tempdir().unwrap();
        let long = root.path().join(format!("{}.css", "x".repeat(251)));
        publish(
            payloads(std::slice::from_ref(&long)),
            plan(root.path(), std::slice::from_ref(&long)),
            &HashMap::new(),
            |_| Ok(()),
        )
        .unwrap();
        assert!(long.is_file());
        let native = root
            .path()
            .join(std::ffi::OsString::from_vec(b"native-\xff.css".to_vec()));
        // The native filesystem is the independent oracle for name support.
        let oracle = fs::File::create_new(&native);
        let native_error = oracle.as_ref().err().map(io::Error::raw_os_error);
        if oracle.is_ok() {
            fs::remove_file(&native).unwrap();
        }
        drop(oracle);
        let result = publish(
            payloads(std::slice::from_ref(&native)),
            plan(root.path(), std::slice::from_ref(&native)),
            &HashMap::new(),
            |_| Ok(()),
        );
        match native_error {
            None => result.unwrap(),
            Some(code) => assert!(
                matches!(result, Err(GrimoireCssError::Io(ref error)) if error.raw_os_error() == code),
                "{result:?}"
            ),
        }
        let conflict = [
            root.path().join("ancestor"),
            root.path().join("ancestor/child.css"),
        ];
        let result = publish(
            payloads(&conflict),
            plan(root.path(), &conflict),
            &HashMap::new(),
            |_| Ok(()),
        );
        assert!(
            matches!(result, Err(GrimoireCssError::OutputConflict { .. })),
            "{result:?}"
        );
        assert!(!conflict[0].exists());
    }

    #[test]
    fn payload_names_can_match_internal_words_and_candidate_backup_names() {
        let root = tempdir().unwrap();
        let paths: Vec<_> = ["old", "restore", ".grimoire-before-0", ".grimoire-before-1"]
            .into_iter()
            .map(|name| root.path().join(name))
            .collect();
        for path in &paths {
            fs::write(path, "old").unwrap();
        }
        publish(
            payloads(&paths),
            plan(root.path(), &paths),
            &HashMap::new(),
            |_| Ok(()),
        )
        .unwrap();
        for path in paths {
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                format!("new:{}", path.file_name().unwrap().to_str().unwrap())
            );
        }
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 4);
    }

    #[cfg(unix)]
    fn chmod(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[cfg(unix)]
    fn fixture() -> (tempfile::TempDir, [PathBuf; 2]) {
        let root = tempdir().unwrap();
        fs::create_dir(root.path().join("a")).unwrap();
        fs::create_dir(root.path().join("b")).unwrap();
        let paths = [
            root.path().join("a/main.css"),
            root.path().join("b/main.css"),
        ];
        for path in &paths {
            fs::write(path, "old").unwrap();
        }
        (root, paths)
    }

    #[cfg(unix)]
    #[test]
    fn real_stage_open_failure_leaves_all_target_bytes_unchanged() {
        let (root, paths) = fixture();
        let result = publish_with(
            payloads(&paths),
            plan(root.path(), &paths),
            &HashMap::new(),
            |_| Ok(()),
            |event, _, areas| {
                if matches!(event, PublicationEvent::Reserved) {
                    use std::os::unix::fs::PermissionsExt;
                    assert!(areas.iter().all(|area| {
                        fs::metadata(area).unwrap().permissions().mode() & 0o777 == 0o700
                    }));
                    chmod(&areas[0].join("main.css"), 0o400);
                }
            },
        );
        assert!(
            matches!(result, Err(GrimoireCssError::Io(ref error)) if error.kind() == io::ErrorKind::PermissionDenied),
            "{result:?}"
        );
        for path in paths {
            assert_eq!(fs::read_to_string(path).unwrap(), "old");
        }
    }

    #[cfg(unix)]
    #[test]
    fn real_second_rename_failure_rolls_back_first_replacement_or_new_file() {
        for first_existed in [true, false] {
            let (root, paths) = fixture();
            if !first_existed {
                fs::remove_file(&paths[0]).unwrap();
            }
            let result = publish_with(
                payloads(&paths),
                plan(root.path(), &paths),
                &HashMap::new(),
                |_| Ok(()),
                |event, index, _| {
                    if matches!(event, PublicationEvent::AfterReplace) && index == 0 {
                        chmod(paths[1].parent().unwrap(), 0o500);
                    }
                },
            );
            chmod(paths[1].parent().unwrap(), 0o700);
            assert!(
                matches!(result, Err(GrimoireCssError::Io(ref error)) if error.kind() == io::ErrorKind::PermissionDenied),
                "{result:?}"
            );
            if first_existed {
                assert_eq!(fs::read_to_string(&paths[0]).unwrap(), "old");
            } else {
                assert!(!paths[0].exists());
            }
            assert_eq!(fs::read_to_string(&paths[1]).unwrap(), "old");
        }
    }

    #[cfg(unix)]
    #[test]
    fn real_rollback_failure_retains_recovery_then_reconcile_restores_originals() {
        let (root, paths) = fixture();
        let result = publish_with(
            payloads(&paths),
            plan(root.path(), &paths),
            &HashMap::new(),
            |_| Ok(()),
            |event, index, _| {
                if matches!(event, PublicationEvent::AfterReplace) && index == 0 {
                    chmod(paths[0].parent().unwrap(), 0o500);
                    chmod(paths[1].parent().unwrap(), 0o500);
                }
            },
        );
        let GrimoireCssError::PublicationRecoveryRequired { recovery } = result.unwrap_err() else {
            panic!("expected real recovery error")
        };
        assert!(recovery.is_pending());
        assert_eq!(
            recovery.paths().unwrap(),
            [fs::canonicalize(&paths[0]).unwrap()]
        );
        assert!(
            recovery.reconcile().is_err(),
            "permissions still block actual rename"
        );
        for path in &paths {
            chmod(path.parent().unwrap(), 0o700);
        }
        recovery.reconcile().unwrap();
        assert!(!recovery.is_pending());
        for path in paths {
            assert_eq!(fs::read_to_string(path).unwrap(), "old");
        }
    }

    #[cfg(unix)]
    #[test]
    fn critical_captured_before_image_and_permissions_survive_failed_reconcile() {
        use crate::core::source_store::SourceRole;
        use std::os::unix::fs::PermissionsExt;
        let (root, paths) = fixture();
        chmod(&paths[0], 0o400);
        let store = SourceStore::new(root.path());
        let (_, original) = store.capture(&paths[0], SourceRole::CriticalHtml).unwrap();
        let originals = HashMap::from([(paths[0].clone(), original)]);
        let result = publish_with(
            payloads(&paths),
            plan(root.path(), &paths),
            &originals,
            |_| store.validate(1),
            |event, index, _| {
                if matches!(event, PublicationEvent::AfterReplace) && index == 0 {
                    chmod(paths[0].parent().unwrap(), 0o500);
                    chmod(paths[1].parent().unwrap(), 0o500);
                }
            },
        );
        let GrimoireCssError::PublicationRecoveryRequired { recovery } = result.unwrap_err() else {
            panic!("expected retained critical before-image")
        };
        assert!(recovery.reconcile().is_err());
        for path in &paths {
            chmod(path.parent().unwrap(), 0o700);
        }
        recovery.reconcile().unwrap();
        assert!(!recovery.is_pending());
        assert_eq!(fs::read_to_string(&paths[0]).unwrap(), "old");
        assert_eq!(
            fs::metadata(&paths[0]).unwrap().permissions().mode() & 0o777,
            0o400
        );
    }

    #[cfg(unix)]
    #[test]
    fn external_edit_is_not_overwritten_during_rollback_or_reconcile() {
        let (root, paths) = fixture();
        let result = publish_with(
            payloads(&paths),
            plan(root.path(), &paths),
            &HashMap::new(),
            |_| Ok(()),
            |event, index, _| {
                if matches!(event, PublicationEvent::AfterReplace) && index == 0 {
                    fs::write(&paths[0], "foreign-edit").unwrap();
                    chmod(paths[1].parent().unwrap(), 0o500);
                }
            },
        );
        chmod(paths[1].parent().unwrap(), 0o700);
        let GrimoireCssError::PublicationRecoveryRequired { recovery } = result.unwrap_err() else {
            panic!("foreign edit must retain recovery")
        };
        assert!(matches!(
            recovery.reconcile(),
            Err(GrimoireCssError::ArtifactModified { .. })
        ));
        assert_eq!(fs::read_to_string(&paths[0]).unwrap(), "foreign-edit");
        assert_eq!(fs::read_to_string(&paths[1]).unwrap(), "old");
    }

    #[cfg(unix)]
    #[test]
    fn failed_post_rename_observation_remains_owned_and_recoverable() {
        let (root, paths) = fixture();
        let result = publish_with(
            payloads(&paths),
            plan(root.path(), &paths),
            &HashMap::new(),
            |_| Ok(()),
            |event, index, _| {
                if matches!(event, PublicationEvent::Renamed) && index == 0 {
                    chmod(paths[0].parent().unwrap(), 0);
                }
            },
        );
        chmod(paths[0].parent().unwrap(), 0o700);
        let GrimoireCssError::PublicationRecoveryRequired { recovery } = result.unwrap_err() else {
            panic!("post-rename failure must retain recovery")
        };
        recovery.reconcile().unwrap();
        for path in paths {
            assert_eq!(fs::read_to_string(path).unwrap(), "old");
        }
    }
    fn locked_plan(root: &Path, paths: &[PathBuf], lock: &OwnershipLock) -> Vec<OutputTarget> {
        let mut paths = paths.to_vec();
        paths.extend(lock.paths().cloned());
        paths.push(lock.path.clone());
        paths.sort();
        paths.dedup();
        plan(root, &paths)
    }

    #[test]
    fn deleted_before_images_and_lock_roll_back_after_a_real_later_rename_failure() {
        for foreign_recreation in [false, true] {
            let root = tempdir().unwrap();
            fs::create_dir(root.path().join("grimoire")).unwrap();
            let root_path = fs::canonicalize(root.path()).unwrap();
            let old = root_path.join("a-old.css");
            let new = root_path.join("z-new.css");
            let lock = OwnershipLock::load(&root_path).unwrap();
            publish_locked(
                payloads(std::slice::from_ref(&old)),
                locked_plan(&root_path, std::slice::from_ref(&old), &lock),
                &HashMap::new(),
                &lock,
                &HashSet::from([old.clone()]),
                |_| Ok(()),
            )
            .unwrap();
            let old_bytes = fs::read(&old).unwrap();
            let old_lock = fs::read(&lock.path).unwrap();
            let lock = OwnershipLock::load(&root_path).unwrap();
            let mut deleted = false;
            let mut failure_triggered = false;
            let result = publish_transaction(
                payloads(std::slice::from_ref(&new)),
                locked_plan(&root_path, std::slice::from_ref(&new), &lock),
                &HashMap::new(),
                Some(&lock),
                &HashSet::from([new.clone()]),
                |_| Ok(()),
                (
                    |event: PublicationEvent, index: usize, areas: &[PathBuf]| {
                        if matches!(event, PublicationEvent::AfterReplace) && index == 0 {
                            assert!(!old.exists(), "stale delete committed before later failure");
                            deleted = true;
                            if foreign_recreation {
                                fs::write(&old, "FOREIGN").unwrap();
                            }
                        }
                        if matches!(event, PublicationEvent::BeforeReplace) && index == 2 {
                            let stage = areas
                                .iter()
                                .map(|area| area.join("z-new.css"))
                                .find(|path| path.exists())
                                .unwrap();
                            fs::remove_file(stage).unwrap();
                            failure_triggered = true;
                        }
                    },
                    NoReport,
                    None,
                ),
            );
            assert!(deleted && failure_triggered);
            assert!(!new.exists());
            assert_eq!(
                fs::read(&lock.path).unwrap(),
                old_lock,
                "lock replacement also rolls back"
            );
            if foreign_recreation {
                let Err(GrimoireCssError::PublicationRecoveryRequired { recovery }) = result else {
                    panic!("expected recovery: {result:?}");
                };
                assert_eq!(
                    recovery.paths().unwrap().as_slice(),
                    std::slice::from_ref(&old)
                );
                assert!(recovery.reconcile().is_err());
                assert_eq!(fs::read_to_string(&old).unwrap(), "FOREIGN");
                fs::remove_file(&old).unwrap();
                recovery.reconcile().unwrap();
                assert!(!recovery.is_pending());
            } else {
                assert!(matches!(result, Err(GrimoireCssError::Io(_))), "{result:?}");
            }
            assert_eq!(fs::read(&old).unwrap(), old_bytes);
            assert_eq!(
                fs::read_dir(root.path()).unwrap().count(),
                2,
                "no owned stages remain after rollback/reconcile"
            );
            OwnershipLock::load(&root_path).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn real_delete_failure_after_replacement_retains_recovery_and_restores_on_reconcile() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempdir().unwrap();
        let root_path = fs::canonicalize(root.path()).unwrap();
        let parent = root_path.join("outputs");
        fs::create_dir(&parent).unwrap();
        fs::create_dir(root_path.join("grimoire")).unwrap();
        let old = parent.join("z-old.css");
        let new = parent.join("a-new.css");
        let lock = OwnershipLock::load(&root_path).unwrap();
        publish_locked(
            payloads(std::slice::from_ref(&old)),
            locked_plan(&root_path, std::slice::from_ref(&old), &lock),
            &HashMap::new(),
            &lock,
            &HashSet::from([old.clone()]),
            |_| Ok(()),
        )
        .unwrap();
        let before_lock = fs::read(&lock.path).unwrap();
        let lock = OwnershipLock::load(&root_path).unwrap();
        let mut triggered = false;
        // Canonical order: lock replacement, new CSS, stale delete.
        let result = publish_transaction(
            payloads(std::slice::from_ref(&new)),
            locked_plan(&root_path, std::slice::from_ref(&new), &lock),
            &HashMap::new(),
            Some(&lock),
            &HashSet::from([new.clone()]),
            |_| Ok(()),
            (
                |event: PublicationEvent, index: usize, _: &[PathBuf]| {
                    if matches!(event, PublicationEvent::BeforeReplace) && index == 2 {
                        fs::set_permissions(&parent, fs::Permissions::from_mode(0o500)).unwrap();
                        triggered = true;
                    }
                },
                NoReport,
                None,
            ),
        );
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(triggered);
        let Err(GrimoireCssError::PublicationRecoveryRequired { recovery }) = result else {
            panic!("expected incomplete rollback: {result:?}");
        };
        assert!(old.is_file(), "failed delete preserves old artifact");
        assert!(new.is_file(), "permission-denied rollback is retained");
        assert_eq!(
            fs::read(&lock.path).unwrap(),
            before_lock,
            "independent lock rollback succeeds"
        );
        recovery.reconcile().unwrap();
        assert!(!new.exists());
        assert!(!recovery.is_pending());
        OwnershipLock::load(&root_path).unwrap();
    }
    #[test]
    fn old_ownership_version_cannot_be_rebased_by_later_output_planning() {
        for stale in [false, true] {
            let root = tempdir().unwrap();
            fs::create_dir(root.path().join("grimoire")).unwrap();
            let root_path = fs::canonicalize(root.path()).unwrap();
            let old = root_path.join("old.css");
            let lock = OwnershipLock::load(&root_path).unwrap();
            publish_locked(
                payloads(std::slice::from_ref(&old)),
                locked_plan(&root_path, std::slice::from_ref(&old), &lock),
                &HashMap::new(),
                &lock,
                &HashSet::from([old.clone()]),
                |_| Ok(()),
            )
            .unwrap();
            let lock = OwnershipLock::load(&root_path).unwrap();
            let before_lock = fs::read(&lock.path).unwrap();
            fs::write(&old, "external edit between load and plan").unwrap();
            let target = if stale {
                root_path.join("new.css")
            } else {
                old.clone()
            };
            let targets = locked_plan(&root_path, std::slice::from_ref(&target), &lock);
            let result = publish_locked(
                payloads(std::slice::from_ref(&target)),
                targets,
                &HashMap::new(),
                &lock,
                &HashSet::from([target.clone()]),
                |_| Ok(()),
            );
            assert!(
                matches!(result, Err(GrimoireCssError::SourceChanged { .. })),
                "{result:?}"
            );
            assert_eq!(
                fs::read_to_string(&old).unwrap(),
                "external edit between load and plan"
            );
            assert_eq!(fs::read(&lock.path).unwrap(), before_lock);
            if stale {
                assert!(!target.exists());
            }
        }
    }
}
