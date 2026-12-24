//! Build a flat site from an ordinary CSS draft and publish the owned result.
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
};

use super::{
    ConfigFs, GrimoireCssError,
    build_summary::{BuildSummary, describe_output},
    file_tracker::OwnershipLock,
    output_plan::{OutputOwner, OutputPlan},
    prepared_artifact::PreparedArtifact,
    publisher::publish_locked,
    source_store::{DirectorySelection, SourceRole, SourceStore},
};
use crate::transmutator::{draft_animation_name, transmute_draft};

pub(crate) const CONFIG_PATH: &str = "grimoire/config/grimoire.config.json";
const SCROLLS: &str = "grimoire/config/grimoire.draft.scrolls.json";
const ANIMATIONS: &str = "grimoire/animations";
pub(crate) const PROJECT_CSS: &str = "dist/styles.css";
const STYLES: [&str; 2] = ["dist/base.css", PROJECT_CSS];

fn owned_config(path: &Path) -> bool {
    path == Path::new(CONFIG_PATH)
        || path == Path::new(SCROLLS)
        || (path.parent() == Some(Path::new(ANIMATIONS))
            && path.extension().is_some_and(|extension| extension == "css")
            && path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(draft_animation_name))
}

fn conflict(path: &Path) -> GrimoireCssError {
    GrimoireCssError::OutputConflict {
        path: path.to_owned(),
        owners: None,
    }
}

fn refuse_foreign_inputs(
    root: &Path,
    store: &SourceStore,
    lock: &OwnershipLock,
) -> Result<(), GrimoireCssError> {
    for (dir, selection) in [
        (
            "grimoire/config",
            DirectorySelection::ExternalConfig(".scrolls.json".into()),
        ),
        (
            "grimoire/config",
            DirectorySelection::ExternalConfig(".variables.json".into()),
        ),
        (ANIMATIONS, DirectorySelection::Animations),
    ] {
        let dir = root.join(dir);
        let entries = match store.directory_entries(&dir) {
            Ok(entries) => entries,
            Err(GrimoireCssError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                store.observe_directory(&dir, selection, &[])?;
                continue;
            }
            Err(error) => return Err(error),
        };
        if let Some(path) = entries
            .iter()
            .find(|path| selection.matches(path) && lock.inherited(path).is_none())
        {
            return Err(conflict(path));
        }
        store.observe_directory(&dir, selection, &entries)?;
    }
    Ok(())
}

pub(crate) struct DraftSummary {
    pub pages: usize,
    pub changed: bool,
    pub project_output: Option<String>,
    pub empty_project_hint: Option<String>,
    pub warnings: Vec<String>,
}

pub(crate) fn build_draft(
    root: &Path,
    css_path: &Path,
    variables_path: Option<&Path>,
    compile: impl FnOnce(&Path) -> Result<(BuildSummary, Vec<String>), GrimoireCssError>,
) -> Result<DraftSummary, GrimoireCssError> {
    let root = fs::canonicalize(root)?;
    let css_path = std::path::absolute(css_path)?;
    let variables_path = variables_path.map(std::path::absolute).transpose()?;
    let extra_roots: Vec<_> = std::iter::once(css_path.as_path())
        .chain(variables_path.as_deref())
        .filter_map(Path::parent)
        .map(Path::to_owned)
        .collect();
    let store = SourceStore::with_allowed_roots(&root, &extra_roots)?;
    let lock = OwnershipLock::load_draft(&root, owned_config)?;
    refuse_foreign_inputs(&root, &store, &lock)?;
    let existing_project = lock.inherited(&root.join(CONFIG_PATH)).is_some();

    let (_, css) = store.capture(&css_path, SourceRole::ExternalConfig)?;
    let draft = transmute_draft(css.content().expect("captured draft").as_str(), &css_path)?;
    let variables = variables_path
        .as_deref()
        .map(|path| store.capture(path, SourceRole::ExternalConfig))
        .transpose()?
        .map(|(_, source)| source);
    let config = ConfigFs::draft_json(
        draft
            .animations
            .iter()
            .map(|animation| format!("{ANIMATIONS}/{}.css", animation.name))
            .collect(),
        variables
            .as_ref()
            .map(|source| source.content().expect("captured variables").as_str()),
    )?;
    let mut outputs = vec![
        (PathBuf::from(CONFIG_PATH), config),
        (
            PathBuf::from(SCROLLS),
            serde_json::to_string_pretty(&draft.scrolls)?,
        ),
    ];
    outputs.extend(draft.animations.iter().map(|animation| {
        (
            PathBuf::from(format!("{ANIMATIONS}/{}.css", animation.name)),
            animation.css.to_owned(),
        )
    }));

    let directory = store.directory_entries(&root)?;
    store.observe_directory(&root, DirectorySelection::DraftHtml, &directory)?;
    let stage = tempfile::Builder::new()
        .prefix(".grimoire-draft-")
        .tempdir_in(&root)?;
    let mut pages = 0;
    for page in directory
        .iter()
        .filter(|path| DirectorySelection::DraftHtml.matches(path))
    {
        if !fs::symlink_metadata(page)?.is_file() {
            return Err(GrimoireCssError::InvalidPath(page.display().to_string()));
        }
        let (_, source) = store.capture_project(page, page)?;
        fs::write(
            stage
                .path()
                .join(page.file_name().expect("directory entry name")),
            source.content().expect("captured HTML").as_str(),
        )?;
        pages += 1;
    }
    if pages == 0 {
        return Err(GrimoireCssError::InvalidInput(
            "No HTML files in the current directory".into(),
        ));
    }
    let tracked: HashSet<_> = outputs.iter().map(|(path, _)| root.join(path)).collect();
    let styles = STYLES.map(|path| root.join(path));
    let mut plan = OutputPlan::new();
    for path in tracked.iter().chain(&styles).chain([&lock.path]) {
        plan.claim(path, OutputOwner::Draft, &store)?;
    }
    for path in lock.paths() {
        plan.claim_stale(path, &store)?;
    }
    let targets = plan.targets();
    for target in &targets {
        let owned = target.path == lock.path
            || lock.inherited(&target.path).is_some()
            || (existing_project && styles.contains(&target.path));
        if target.canonical != target.path || (target.version.is_some() && !owned) {
            return Err(conflict(&target.path));
        }
    }

    for (path, contents) in &outputs {
        let target = stage.path().join(path);
        fs::create_dir_all(target.parent().expect("draft output parent"))?;
        fs::write(target, contents)?;
    }
    let (summary, warnings) = compile(stage.path())?;
    let project_path = stage.path().join(PROJECT_CSS);
    let project_report = summary
        .output_reports
        .iter()
        .find(|report| report.path == project_path);
    let mut empty_project_hint = None;
    for style in STYLES {
        let css = fs::read_to_string(stage.path().join(style))?;
        if style == PROJECT_CSS && css.trim().is_empty() {
            empty_project_hint = Some(match draft.scrolls.scrolls.as_slice() {
                [scroll] => format!(
                    "Check for the class {:?} in the HTML where the draft selectors should start, then run grimoire_css build.",
                    scroll.name
                ),
                _ => "Check that the HTML contains the leading classes from the draft.".into(),
            });
        }
        outputs.push((PathBuf::from(style), css));
    }
    let artifacts = outputs
        .into_iter()
        .map(|(path, text)| PreparedArtifact::generated(root.join(path), text))
        .collect::<Result<Vec<_>, _>>()?;
    let changed = publish_locked(artifacts, targets, &HashMap::new(), &lock, &tracked, |_| {
        store.validate(1)?;
        lock.validate()?;
        plan.validate()
    })?;
    Ok(DraftSummary {
        pages,
        changed,
        project_output: project_report.map(|report| {
            let status = if changed { "Wrote" } else { "Unchanged" };
            describe_output(report, stage.path(), status)
        }),
        empty_project_hint,
        warnings,
    })
}
