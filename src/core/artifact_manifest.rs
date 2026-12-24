//! Declared generated slots are excluded before any project payload is captured.
use super::{
    GrimoireCssError,
    output_plan::{OutputLocations, location},
};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

fn stage_name(name: &std::ffi::OsStr) -> bool {
    let Some(suffix) = name
        .to_str()
        .and_then(|name| name.strip_prefix(STAGE_PREFIX))
    else {
        return false;
    };
    let Some((pid, serial)) = suffix.split_once('-') else {
        return false;
    };
    !pid.is_empty()
        && !serial.is_empty()
        && pid.bytes().all(|byte| byte.is_ascii_digit())
        && serial.bytes().all(|byte| byte.is_ascii_digit())
        && pid.parse::<u32>().is_ok()
        && serial.parse::<u64>().is_ok()
}

/// The bytes that every stage directory name starts with.
const STAGE_PREFIX: &str = ".grimoire-stage-";

fn in_stage(path: &Path) -> Result<bool, GrimoireCssError> {
    // A component name is a part of the path's bytes: without the prefix, no component is a
    // stage directory, and neither the ancestors nor the last component need a test.
    if !path
        .as_os_str()
        .as_encoded_bytes()
        .windows(STAGE_PREFIX.len())
        .any(|window| window == STAGE_PREFIX.as_bytes())
    {
        return Ok(false);
    }
    if path
        .ancestors()
        .skip(1)
        .any(|parent| parent.file_name().is_some_and(stage_name))
    {
        return Ok(true);
    }
    if path.file_name().is_some_and(stage_name) {
        return match fs::symlink_metadata(path) {
            Ok(metadata) => Ok(metadata.is_dir()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        };
    }
    Ok(false)
}

#[derive(Clone)]
pub(crate) struct ArtifactExclusions {
    paths: HashSet<PathBuf>,
    locations: OutputLocations,
    stage_dirs: Vec<PathBuf>,
    #[cfg(unix)]
    lock_links: HashSet<(u64, u64)>,
    #[cfg(not(unix))]
    lock_links: HashSet<PathBuf>,
}

impl ArtifactExclusions {
    pub(crate) fn include_outputs<'a>(&mut self, paths: impl Iterator<Item = &'a PathBuf>) {
        self.paths.extend(paths.cloned());
    }
    pub(crate) fn new() -> Self {
        Self {
            paths: HashSet::new(),
            locations: OutputLocations::default(),
            stage_dirs: Vec::new(),
            lock_links: HashSet::new(),
        }
    }

    pub(crate) fn include_stages(&mut self, paths: &[PathBuf]) {
        self.stage_dirs.extend_from_slice(paths);
    }

    pub(crate) fn in_stage_directory(&self, canonical: &Path) -> bool {
        self.stage_dirs
            .iter()
            .any(|directory| canonical.starts_with(directory))
    }

    pub(crate) fn output(&mut self, path: &Path) -> Result<(), GrimoireCssError> {
        self.paths.insert(self.locations.identity(path)?.0);
        Ok(())
    }

    pub(crate) fn output_known(
        &mut self,
        path: &Path,
        identity: &super::prepared_artifact::OutputIdentity,
    ) -> Result<(), GrimoireCssError> {
        self.paths.insert(
            self.locations
                .observe_known(path, &identity.path, identity.version)?
                .0,
        );
        Ok(())
    }

    pub(crate) fn lock_slot(&mut self, path: &Path, enabled: bool) -> Result<(), GrimoireCssError> {
        if enabled {
            return self.output(path);
        }
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_symlink() => {
                #[cfg(unix)]
                self.lock_links.insert((metadata.dev(), metadata.ino()));
                #[cfg(not(unix))]
                self.lock_links.insert(std::path::absolute(path)?);
            }
            Ok(metadata) if metadata.is_file() => {
                self.paths.insert(location(path)?);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.paths.insert(self.locations.missing(path)?);
            }
            Ok(_) => {}
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    pub(crate) fn contains(
        &self,
        display: &Path,
        canonical: &Path,
    ) -> Result<bool, GrimoireCssError> {
        // An equal canonical path gives the same answer; it is tested once.
        if in_stage(display)?
            || (display.as_os_str() != canonical.as_os_str() && in_stage(canonical)?)
            || self.paths.contains(canonical)
            || self.in_stage_directory(canonical)
        {
            return Ok(true);
        }
        if self.lock_links.is_empty() {
            return Ok(false);
        }
        #[cfg(unix)]
        {
            match fs::symlink_metadata(display) {
                Ok(metadata) => Ok(self.lock_links.contains(&(metadata.dev(), metadata.ino()))),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
                Err(error) => Err(error.into()),
            }
        }
        #[cfg(not(unix))]
        {
            Ok(self.lock_links.contains(&std::path::absolute(display)?))
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use tempfile::tempdir;

    // A stage directory is excluded by the display path, by the canonical path behind a link and
    // as the last component; a file with a stage name and a name that only starts like one are not.
    #[test]
    fn stage_directories_are_found_by_either_path() {
        let fixture = tempdir().unwrap();
        let root = fs::canonicalize(fixture.path()).unwrap();
        let stage = root.join(".grimoire-stage-12-3");
        fs::create_dir(&stage).unwrap();
        fs::write(stage.join("a.html"), "").unwrap();
        std::os::unix::fs::symlink(&stage, root.join("alias")).unwrap();
        let file = root.join(".grimoire-stage-4-5");
        fs::write(&file, "").unwrap();
        let other = root.join(".grimoire-stage-x");
        fs::create_dir(&other).unwrap();
        fs::write(other.join("a.html"), "").unwrap();
        let exclusions = ArtifactExclusions::new();
        let contains = |display: &Path, canonical: &Path| exclusions.contains(display, canonical);
        assert!(contains(&stage.join("a.html"), &stage.join("a.html")).unwrap());
        assert!(contains(&stage, &stage).unwrap());
        assert!(contains(&root.join("alias/a.html"), &stage.join("a.html")).unwrap());
        assert!(!contains(&file, &file).unwrap());
        assert!(!contains(&other.join("a.html"), &other.join("a.html")).unwrap());
        assert!(!contains(&root.join("a.html"), &root.join("a.html")).unwrap());
    }
}
