//! Prewrite canonical ownership; publication/recovery belongs to the publisher.
use super::{GrimoireCssError, filesystem::InputVersion, source_store::SourceStore};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::{
    collections::HashMap,
    fs,
    path::{Component, Path, PathBuf},
};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum OutputOwner {
    Bundle(usize),
    Source(usize, PathBuf, u64),
    Shared(usize),
    Critical(usize),
    Lock,
    Draft,
    Stale,
}

impl OutputOwner {
    /// The config entry, as a JSON path, for conflict messages.
    fn entry(&self) -> String {
        match self {
            Self::Bundle(index) | Self::Source(index, ..) => format!("projects[{index}]"),
            Self::Shared(index) => format!("shared[{index}]"),
            Self::Critical(index) => format!("critical[{index}]"),
            Self::Lock => "the lock file".into(),
            Self::Draft => "the draft command".into(),
            Self::Stale => "an output of an earlier build".into(),
        }
    }
}

pub(crate) struct OutputTarget {
    pub path: PathBuf,
    pub canonical: PathBuf,
    pub version: Option<InputVersion>,
}

/// Missing siblings share only their directory location within one observation batch.
/// Leaf metadata is always fresh; final validation starts a separate batch.
#[derive(Clone, Default)]
pub(crate) struct OutputLocations {
    missing_parents: HashMap<PathBuf, PathBuf>,
}

impl OutputLocations {
    pub(crate) fn identity(
        &mut self,
        path: &Path,
    ) -> Result<(PathBuf, Option<fs::Metadata>), GrimoireCssError> {
        let metadata = target_metadata(path)?;
        let canonical = if metadata.is_some() {
            location(&std::path::absolute(path)?)?
        } else {
            self.missing(path)?
        };
        Ok((canonical, metadata))
    }

    /// Reuse an exact accepted location only after a fresh native version observation.
    /// Parent resolution is shared only within this observation batch.
    pub(crate) fn observe_known(
        &mut self,
        path: &Path,
        canonical: &Path,
        version: Option<InputVersion>,
    ) -> Result<(PathBuf, Option<fs::Metadata>), GrimoireCssError> {
        let metadata = target_metadata(path)?;
        #[cfg(not(unix))]
        let _ = (canonical, version);
        #[cfg(unix)]
        if version.is_some() && metadata.as_ref().map(InputVersion::of).transpose()? == version {
            let absolute = std::path::absolute(path)?;
            let parent = absolute.parent().ok_or_else(|| conflict(path))?;
            let resolved = match self.missing_parents.get(parent) {
                Some(resolved) => resolved,
                None => {
                    self.missing_parents
                        .insert(parent.to_owned(), location(parent)?);
                    &self.missing_parents[parent]
                }
            };
            if Some(resolved.as_path()) == canonical.parent() {
                return Ok((canonical.to_owned(), metadata));
            }
        }
        let canonical = if metadata.is_some() {
            location(&std::path::absolute(path)?)?
        } else {
            self.missing(path)?
        };
        Ok((canonical, metadata))
    }

    /// The caller has just observed NotFound for this leaf.
    pub(crate) fn missing(&mut self, path: &Path) -> Result<PathBuf, GrimoireCssError> {
        let path = std::path::absolute(path)?;
        let parent = path.parent().ok_or_else(|| conflict(&path))?;
        let mut canonical = match self.missing_parents.get(parent) {
            Some(canonical) => canonical.clone(),
            None => {
                let canonical = location(parent)?;
                self.missing_parents
                    .insert(parent.to_owned(), canonical.clone());
                canonical
            }
        };
        match path.components().next_back() {
            Some(Component::Normal(name)) => canonical.push(name),
            Some(Component::ParentDir) => {
                canonical.pop();
            }
            Some(Component::CurDir) => {}
            _ => return Err(conflict(&path)),
        }
        Ok(canonical)
    }
}

struct OutputObservation {
    path: PathBuf,
    owner: OutputOwner,
    version: Option<InputVersion>,
}

pub(crate) struct OutputPlan {
    paths: HashMap<PathBuf, OutputObservation>,
    locations: OutputLocations,
    #[cfg(unix)]
    physical: HashMap<(u64, u64), PathBuf>,
}

fn conflict(path: &Path) -> GrimoireCssError {
    GrimoireCssError::OutputConflict {
        path: path.to_owned(),
        owners: None,
    }
}

/// Canonicalize the existing prefix; normalize the not-yet-created suffix.
pub(crate) fn location(path: &Path) -> Result<PathBuf, GrimoireCssError> {
    match fs::canonicalize(path) {
        Ok(path) => Ok(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut parent = location(path.parent().ok_or_else(|| conflict(path))?)?;
            match path.components().next_back() {
                Some(Component::Normal(name)) => parent.push(name),
                Some(Component::ParentDir) => {
                    parent.pop();
                }
                Some(Component::CurDir) => {}
                _ => return Err(conflict(path)),
            }
            Ok(parent)
        }
        Err(error) => Err(error.into()),
    }
}

/// Observe native metadata without resolving a location or following the leaf.
pub(crate) fn target_metadata(path: &Path) -> Result<Option<fs::Metadata>, GrimoireCssError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_file() || metadata.is_symlink() => Err(conflict(path)),
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn target_identity(
    path: &Path,
) -> Result<(PathBuf, Option<fs::Metadata>), GrimoireCssError> {
    OutputLocations::default().identity(path)
}

impl OutputPlan {
    pub(crate) fn claim_stale(
        &mut self,
        path: &Path,
        store: &SourceStore,
    ) -> Result<(), GrimoireCssError> {
        let (key, metadata) = self.locations.identity(path)?;
        if store.output_overlaps_input(&key, metadata.as_ref(), false)? {
            return Err(conflict(path));
        }
        if self.paths.contains_key(&key) {
            return Ok(());
        }
        self.claim(path, OutputOwner::Stale, store)
    }
    pub(crate) fn new() -> Self {
        Self {
            paths: HashMap::new(),
            locations: OutputLocations::default(),
            #[cfg(unix)]
            physical: HashMap::new(),
        }
    }

    pub(crate) fn claim(
        &mut self,
        path: &Path,
        owner: OutputOwner,
        store: &SourceStore,
    ) -> Result<(), GrimoireCssError> {
        self.claim_checked(path, owner, None, None, |key, metadata, critical| {
            store.output_overlaps_input(key, metadata, critical)
        })
    }

    pub(crate) fn claim_with_inputs(
        &mut self,
        path: &Path,
        owner: OutputOwner,
        inputs: &super::source_store::InputAliases<'_>,
        known: Option<&super::prepared_artifact::OutputIdentity>,
    ) -> Result<(), GrimoireCssError> {
        self.claim_observed(path, owner, inputs, known, None)
    }

    pub(crate) fn claim_observed(
        &mut self,
        path: &Path,
        owner: OutputOwner,
        inputs: &super::source_store::InputAliases<'_>,
        known: Option<&super::prepared_artifact::OutputIdentity>,
        observed: Option<&fs::Metadata>,
    ) -> Result<(), GrimoireCssError> {
        self.claim_checked(path, owner, known, observed, |key, metadata, critical| {
            Ok(inputs.overlaps(key, metadata, critical))
        })
    }

    fn claim_checked(
        &mut self,
        path: &Path,
        owner: OutputOwner,
        known: Option<&super::prepared_artifact::OutputIdentity>,
        observed: Option<&fs::Metadata>,
        overlaps: impl FnOnce(&Path, Option<&fs::Metadata>, bool) -> Result<bool, GrimoireCssError>,
    ) -> Result<(), GrimoireCssError> {
        let (key, metadata) = match known {
            Some(identity) => {
                if let Some(metadata) = observed
                    && path == identity.path
                    && Some(InputVersion::of(metadata)?) == identity.version
                {
                    (identity.path.clone(), Some(metadata.clone()))
                } else {
                    self.locations
                        .observe_known(path, &identity.path, identity.version)?
                }
            }
            None => self.locations.identity(path)?,
        };
        if let Some(previous) = self.paths.get(&key) {
            return if previous.owner == owner {
                Ok(())
            } else {
                Err(GrimoireCssError::OutputConflict {
                    path: path.to_owned(),
                    owners: Some(Box::new((previous.owner.entry(), owner.entry()))),
                })
            };
        }
        if overlaps(
            &key,
            metadata.as_ref(),
            matches!(owner, OutputOwner::Critical(_)),
        )? {
            return Err(conflict(path));
        }
        #[cfg(unix)]
        if let Some(metadata) = &metadata {
            let physical = (metadata.dev(), metadata.ino());
            if self.physical.contains_key(&physical) {
                return Err(conflict(path));
            }
            self.physical.insert(physical, key.clone());
        }
        let version = metadata.as_ref().map(InputVersion::of).transpose()?;
        self.paths.insert(
            key,
            OutputObservation {
                path: path.to_owned(),
                owner,
                version,
            },
        );
        Ok(())
    }

    pub(crate) fn canonical_subset(
        &self,
        paths: &std::collections::HashSet<PathBuf>,
    ) -> std::collections::HashSet<PathBuf> {
        if paths.is_empty() {
            return std::collections::HashSet::new();
        }
        self.paths
            .iter()
            .filter(|(_, output)| paths.contains(&output.path))
            .map(|(canonical, _)| canonical.clone())
            .collect()
    }

    pub(crate) fn targets(&self) -> Vec<OutputTarget> {
        self.paths
            .iter()
            .map(|(canonical, output)| OutputTarget {
                path: output.path.clone(),
                canonical: canonical.clone(),
                version: output.version,
            })
            .collect()
    }

    pub(crate) fn validate(&self) -> Result<(), GrimoireCssError> {
        let mut locations = OutputLocations::default();
        let mut outputs: Vec<_> = self.paths.iter().collect();
        outputs.sort_unstable_by_key(|(canonical, _)| *canonical);
        for (canonical, output) in outputs {
            let changed = || GrimoireCssError::SourceChanged {
                path: output.path.clone(),
            };
            let (current, metadata) = locations
                .observe_known(&output.path, canonical, output.version)
                .map_err(|error| match error {
                    GrimoireCssError::OutputConflict { .. } => changed(),
                    error => error,
                })?;
            if &current != canonical
                || metadata.as_ref().map(InputVersion::of).transpose()? != output.version
            {
                return Err(changed());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn known_output_identity_rejects_retargeted_parent_and_foreign_leaf() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("first");
        let second = root.path().join("second");
        fs::create_dir(&first).unwrap();
        fs::create_dir(&second).unwrap();
        fs::write(first.join("a.css"), "OLD").unwrap();
        fs::hard_link(first.join("a.css"), second.join("a.css")).unwrap();
        let alias = root.path().join("alias");
        symlink(&first, &alias).unwrap();
        let path = alias.join("a.css");
        let (canonical, metadata) = target_identity(&path).unwrap();
        let version = metadata.as_ref().map(InputVersion::of).transpose().unwrap();
        fs::remove_file(&alias).unwrap();
        symlink(&second, &alias).unwrap();
        let (actual, _) = OutputLocations::default()
            .observe_known(&path, &canonical, version)
            .unwrap();
        assert_ne!(
            actual, canonical,
            "same inode through a retargeted parent must resolve the new location"
        );
        fs::write(&path, "FOREIGN").unwrap();
        let (_, metadata) = OutputLocations::default()
            .observe_known(&path, &canonical, version)
            .unwrap();
        assert_ne!(
            metadata.as_ref().map(InputVersion::of).transpose().unwrap(),
            version
        );
    }

    #[test]
    fn missing_siblings_and_parent_components_keep_their_output_locations() {
        let root = tempfile::tempdir().unwrap();
        let canonical = fs::canonicalize(root.path()).unwrap();
        let mut locations = OutputLocations::default();
        for (logical, expected) in [
            ("new/nested/a.css", "new/nested/a.css"),
            ("new/nested/b.css", "new/nested/b.css"),
            ("new/../one.css", "one.css"),
            ("./two.css", "two.css"),
        ] {
            let (actual, metadata) = locations.identity(&root.path().join(logical)).unwrap();
            assert_eq!(actual, canonical.join(expected));
            assert!(metadata.is_none());
        }
        assert!(
            !root.path().join("new").exists(),
            "planning does not create parents"
        );
    }

    #[test]
    fn a_batch_observes_new_leaf_versions_and_types_after_an_earlier_missing_leaf() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("new/a.css");
        let mut locations = OutputLocations::default();
        assert!(locations.identity(&path).unwrap().1.is_none());
        fs::create_dir(root.path().join("new")).unwrap();
        fs::write(&path, "first").unwrap();
        let first = InputVersion::of(&locations.identity(&path).unwrap().1.unwrap()).unwrap();
        fs::write(&path, "second version").unwrap();
        let second = InputVersion::of(&locations.identity(&path).unwrap().1.unwrap()).unwrap();
        assert_ne!(first, second, "directory reuse cannot reuse leaf metadata");
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(matches!(
            locations.identity(&path),
            Err(GrimoireCssError::OutputConflict { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn final_validation_rejects_a_retargeted_parent_of_missing_siblings() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("first")).unwrap();
        fs::create_dir(root.path().join("second")).unwrap();
        let alias = root.path().join("alias");
        symlink("first", &alias).unwrap();
        let store = SourceStore::new(root.path());
        let mut plan = OutputPlan::new();
        plan.claim(&alias.join("a.css"), OutputOwner::Bundle(0), &store)
            .unwrap();
        plan.claim(&alias.join("b.css"), OutputOwner::Bundle(1), &store)
            .unwrap();
        plan.validate().unwrap();
        fs::remove_file(&alias).unwrap();
        symlink("second", &alias).unwrap();
        assert!(matches!(
            plan.validate(),
            Err(GrimoireCssError::SourceChanged { .. })
        ));
        assert!(
            fs::read_dir(root.path().join("first"))
                .unwrap()
                .next()
                .is_none()
        );
        assert!(
            fs::read_dir(root.path().join("second"))
                .unwrap()
                .next()
                .is_none()
        );
    }
}
