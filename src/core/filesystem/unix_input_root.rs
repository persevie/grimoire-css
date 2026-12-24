//! Descriptor-bound content opening. Canonical names/metadata are hints, not authority.
mod directory;
use crate::core::{
    GrimoireCssError,
    filesystem::InputVersion,
    input_limits::{MAX_SOURCE_BYTES, exceeded},
};
pub(crate) use directory::OpenedDirectory;
use rustix::fs::{Mode, OFlags, open, openat};
use std::{
    fs,
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileIdentity {
    device: u64,
    inode: u64,
}

impl FileIdentity {
    fn of(metadata: &fs::Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        }
    }
}

pub(crate) struct UnixInputRoot {
    path: PathBuf,
    directory: fs::File,
    identity: FileIdentity,
}

pub(crate) struct PreparedInput<'root> {
    root: &'root UnixInputRoot,
    display_path: PathBuf,
    canonical: PathBuf,
    identity: FileIdentity,
    version: InputVersion,
    is_directory: bool,
    is_regular_file: bool,
}

fn directory_flags() -> OFlags {
    // rustix1.1.3 lacks Darwin O_SEARCH. This documented O_EXEC access bit,
    // combined with DIRECTORY, requests lookup without directory-list access.
    // ABI: apple-oss-distributions/xnu bsd/sys/fcntl.h; locked libc0.2.178 agrees.
    // Replace with the named safe flag when the pinned API exposes it.
    #[cfg(target_os = "macos")]
    const DARWIN_SEARCH_ACCESS: u32 = 0x4000_0000;
    #[cfg(target_os = "macos")]
    let access = OFlags::from_bits_retain(DARWIN_SEARCH_ACCESS);
    #[cfg(target_os = "linux")]
    let access = OFlags::PATH;
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let access = OFlags::RDONLY;
    access | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK
}

fn changed(path: &Path) -> GrimoireCssError {
    GrimoireCssError::SourceChanged {
        path: path.to_owned(),
    }
}

impl UnixInputRoot {
    pub(crate) fn new(path: &Path) -> Result<Self, GrimoireCssError> {
        let path = fs::canonicalize(path)?;
        let expected = FileIdentity::of(&fs::metadata(&path)?);
        let directory =
            fs::File::from(open(&path, directory_flags(), Mode::empty()).map_err(io::Error::from)?);
        let metadata = directory.metadata()?;
        if !metadata.is_dir() || FileIdentity::of(&metadata) != expected {
            return Err(changed(&path));
        }
        Ok(Self {
            path,
            directory,
            identity: expected,
        })
    }

    /// Carry the same opened authority into a new attempt; never reopen by name.
    pub(crate) fn try_clone(&self) -> Result<Self, GrimoireCssError> {
        self.check_root()?;
        Ok(Self {
            path: self.path.clone(),
            directory: self.directory.try_clone()?,
            identity: self.identity,
        })
    }

    pub(crate) fn check_root(&self) -> Result<(), GrimoireCssError> {
        let metadata = fs::symlink_metadata(&self.path).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                changed(&self.path)
            } else {
                error.into()
            }
        })?;
        if !metadata.is_dir() || FileIdentity::of(&metadata) != self.identity {
            return Err(changed(&self.path));
        }
        Ok(())
    }

    /// The canonical path of this root.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// The error for a path whose canonical path lies outside this root.
    pub(crate) fn outside(&self, path: &Path) -> GrimoireCssError {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "input resolves outside the allowed root: {}",
                path.display()
            ),
        )
        .into()
    }

    /// `path` is already resolved by the caller, including a relative library root.
    pub(crate) fn prepare(&self, path: &Path) -> Result<PreparedInput<'_>, GrimoireCssError> {
        self.check_root()?;
        let canonical = fs::canonicalize(path)?;
        if !canonical.starts_with(&self.path) {
            return Err(self.outside(path));
        }
        let metadata = fs::metadata(&canonical)?;
        let identity = FileIdentity::of(&metadata);
        let version = InputVersion::of(&metadata)?;
        Ok(PreparedInput {
            root: self,
            display_path: path.to_owned(),
            canonical,
            identity,
            version,
            is_directory: metadata.is_dir(),
            is_regular_file: metadata.is_file(),
        })
    }
}

impl UnixInputRoot {
    /// Opens the parent directories of `relative` from the root descriptor, each without
    /// following a link. `None` is the root itself.
    fn open_parents(
        &self,
        display: &Path,
        relative: &Path,
    ) -> Result<Option<fs::File>, GrimoireCssError> {
        let mut directory = None;
        for component in relative.parent().unwrap_or(Path::new("")).components() {
            let Component::Normal(name) = component else {
                return Err(GrimoireCssError::InvalidPath(
                    display.to_string_lossy().into_owned(),
                ));
            };
            let parent = directory.as_ref().unwrap_or(&self.directory);
            let next = fs::File::from(
                openat(parent, name, directory_flags(), Mode::empty()).map_err(io::Error::from)?,
            );
            directory = Some(next);
        }
        Ok(directory)
    }

    /// Opens the regular file at `canonical` and returns it with its metadata. Discovery gave
    /// `canonical`, so it is not resolved again: no component and not the file may be a link
    /// (`ELOOP`, `ENOTDIR`: the path changed since discovery), and the version comes from the
    /// opened descriptor.
    pub(crate) fn open_discovered_file(
        &self,
        display: &Path,
        canonical: &Path,
    ) -> Result<(fs::File, fs::Metadata), GrimoireCssError> {
        let opened = (|| {
            self.check_root()?;
            let relative = canonical
                .strip_prefix(&self.path)
                .map_err(|_| self.outside(display))?;
            let leaf = relative.file_name().ok_or_else(|| {
                GrimoireCssError::InvalidInput(format!(
                    "input must name a regular file: {}",
                    display.display()
                ))
            })?;
            let directory = self.open_parents(display, relative)?;
            let parent = directory.as_ref().unwrap_or(&self.directory);
            let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
            let file = openat(parent, leaf, flags, Mode::empty())
                .map(fs::File::from)
                .map_err(io::Error::from)?;
            Ok::<_, GrimoireCssError>(file)
        })();
        let file = opened.map_err(|error| match error {
            GrimoireCssError::Io(ref io)
                if matches!(
                    rustix::io::Errno::from_io_error(io),
                    Some(rustix::io::Errno::LOOP | rustix::io::Errno::NOTDIR)
                ) =>
            {
                changed(display)
            }
            error => error,
        })?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(GrimoireCssError::InvalidInput(format!(
                "input is not a regular file: {}",
                display.display()
            )));
        }
        self.check_root()?;
        if metadata.len() > MAX_SOURCE_BYTES as u64 {
            return Err(exceeded("input bytes", MAX_SOURCE_BYTES, (0, 0)));
        }
        Ok((file, metadata))
    }
}

impl PreparedInput<'_> {
    pub(crate) fn is_directory(&self) -> bool {
        self.is_directory
    }

    pub(crate) fn is_regular_file(&self) -> bool {
        self.is_regular_file
    }

    pub(crate) fn canonical_path(&self) -> &Path {
        &self.canonical
    }

    pub(crate) fn version(&self) -> InputVersion {
        self.version
    }

    pub(crate) fn path(&self) -> &Path {
        &self.display_path
    }

    /// Return only a checked, regular descriptor. Never reopen its display path.
    pub(crate) fn open(self) -> Result<(impl Read, usize), GrimoireCssError> {
        self.root.check_root()?;
        let relative = self
            .canonical
            .strip_prefix(&self.root.path)
            .map_err(|_| io::Error::from(io::ErrorKind::PermissionDenied))?;
        let leaf = relative.file_name().ok_or_else(|| {
            GrimoireCssError::InvalidInput(format!(
                "input must name a regular file: {}",
                self.display_path.display()
            ))
        })?;
        let directory = self.root.open_parents(&self.display_path, relative)?;
        let parent = directory.as_ref().unwrap_or(&self.root.directory);
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
        let file = openat(parent, leaf, flags, Mode::empty())
            .map(fs::File::from)
            .map_err(io::Error::from)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(GrimoireCssError::InvalidInput(format!(
                "input is not a regular file: {}",
                self.display_path.display()
            )));
        }
        if FileIdentity::of(&metadata) != self.identity {
            return Err(changed(&self.display_path));
        }
        self.root.check_root()?;
        if metadata.len() > MAX_SOURCE_BYTES as u64 {
            return Err(exceeded("input bytes", MAX_SOURCE_BYTES, (0, 0)));
        }
        Ok((file, metadata.len() as usize))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Filesystem, parser::ParserFs, source_store::SourceStore};
    use miette::Diagnostic;
    use std::{
        os::unix::fs::symlink,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    use tempfile::tempdir;

    #[test]
    fn rooted_capture_preserves_aliases_and_rejects_outside_targets() {
        let fixture = tempdir().unwrap();
        let root = fixture.path().join("project[1]-🧙");
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("tree")).unwrap();
        fs::write(root.join("tree/🧙.txt"), "inside é").unwrap();
        fs::write(fixture.path().join("outside.txt"), "outside").unwrap();
        let authority = UnixInputRoot::new(&root).unwrap();
        symlink("tree/🧙.txt", root.join("relative")).unwrap();
        symlink(
            fs::canonicalize(root.join("tree/🧙.txt")).unwrap(),
            root.join("absolute"),
        )
        .unwrap();
        symlink("../outside.txt", root.join("escape")).unwrap();
        symlink("cycle-b", root.join("cycle-a")).unwrap();
        symlink("cycle-a", root.join("cycle-b")).unwrap();
        fs::hard_link(root.join("tree/🧙.txt"), root.join("hardlink")).unwrap();
        for name in [
            "tree/🧙.txt",
            "relative",
            "absolute",
            "hardlink",
            "tree/../relative",
        ] {
            let path = root.join(name);
            let captured = Filesystem::read_source_file_rooted(&path, &authority).unwrap();
            assert_eq!(captured.path(), Some(path.as_path()));
            assert_eq!(captured.content().unwrap().as_str(), "inside é");
        }
        let alias = root.join("relative");
        let prepared = authority.prepare(&alias).unwrap();
        fs::remove_file(&alias).unwrap();
        symlink("../outside.txt", &alias).unwrap();
        let captured = Filesystem::read_prepared_with_budget(
            prepared,
            &crate::core::PROCESS_CAPTURE_BUDGET,
            &crate::core::metadata_budget::PROCESS_METADATA_BUDGET,
        )
        .unwrap();
        assert_eq!(
            captured.content().unwrap().as_str(),
            "inside é",
            "the token grants the normalized object, not a reused alias name"
        );
        for path in [
            root.join("escape"),
            root.join("../outside.txt"),
            fixture.path().join("outside.txt"),
        ] {
            assert!(
                matches!(authority.prepare(&path), Err(GrimoireCssError::Io(error)) if error.kind() == io::ErrorKind::PermissionDenied)
            );
        }
        assert!(authority.prepare(&root.join("cycle-a")).is_err());
        assert!(Filesystem::read_source_file_rooted(&root.join("tree"), &authority).is_err());
    }

    #[test]
    fn prepared_capture_rejects_target_ancestor_and_identity_replacement() {
        for change in ["target", "ancestor", "identity"] {
            let fixture = tempdir().unwrap();
            let root = fixture.path().join("root");
            fs::create_dir(&root).unwrap();
            fs::create_dir(root.join("tree")).unwrap();
            fs::create_dir(fixture.path().join("outside")).unwrap();
            let path = root.join("tree/input.txt");
            fs::write(&path, "inside").unwrap();
            fs::write(fixture.path().join("outside/input.txt"), "outside").unwrap();
            let authority = UnixInputRoot::new(&root).unwrap();
            let prepared = authority.prepare(&path).unwrap();
            if change == "ancestor" {
                fs::rename(root.join("tree"), root.join("original-tree")).unwrap();
                symlink(fixture.path().join("outside"), root.join("tree")).unwrap();
            } else {
                fs::rename(&path, root.join("original-file")).unwrap();
                if change == "target" {
                    symlink(fixture.path().join("outside/input.txt"), &path).unwrap();
                } else {
                    fs::write(&path, "new regular object").unwrap();
                }
            }
            let result = Filesystem::read_prepared_with_budget(
                prepared,
                &crate::core::PROCESS_CAPTURE_BUDGET,
                &crate::core::metadata_budget::PROCESS_METADATA_BUDGET,
            );
            if change == "identity" {
                assert!(matches!(
                    result,
                    Err(GrimoireCssError::SourceChanged { .. })
                ));
            } else {
                assert!(result.is_err());
                // This real ambient-open negative control establishes that the
                // replacement exposes outside bytes through the old pathname.
                assert_eq!(fs::read_to_string(&path).unwrap(), "outside");
            }
        }
    }

    #[test]
    fn store_keeps_its_root_grant_and_source_changed_diagnostic_code() {
        let fixture = tempdir().unwrap();
        let root = fixture.path().join("root");
        fs::create_dir(&root).unwrap();
        let path = root.join("input.html");
        fs::write(&path, "<p class='color:red'>").unwrap();
        let parser = ParserFs::new(&root);
        let store = SourceStore::new(&root);
        let paths = vec![path.to_string_lossy().into_owned()];
        assert_eq!(
            parser.collect_source_files(&paths, &store).unwrap().len(),
            1
        );
        fs::rename(&root, fixture.path().join("original-root")).unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(&path, "<p class='color:blue'>").unwrap();
        let error = parser.collect_source_files(&paths, &store).unwrap_err();
        assert!(matches!(error, GrimoireCssError::SourceChanged { .. }));
        let error = error.with_source(std::sync::Arc::new(
            crate::core::SourceFile::new_path_only(Some(path), "context".into()).unwrap(),
        ));
        let diagnostic = crate::infrastructure::GrimoireCssDiagnostic::from(&error);
        assert_eq!(
            diagnostic.code().unwrap().to_string(),
            "grimoire_css::source_changed"
        );
        assert!(diagnostic.source_code().is_none());
        fs::rename(&root, fixture.path().join("replacement-root")).unwrap();
        assert!(matches!(
            parser.collect_source_files(&paths, &store),
            Err(GrimoireCssError::SourceChanged { .. })
        ));
    }

    #[test]
    fn project_capture_rejects_outside_alias_and_supports_concurrent_store_capture() {
        let fixture = tempdir().unwrap();
        let root = fixture.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("inside.html"), "<p class='color:red'>").unwrap();
        fs::write(
            fixture.path().join("outside.html"),
            "<p class='color:blue'>",
        )
        .unwrap();
        symlink("../outside.html", root.join("alias.html")).unwrap();
        let parser = ParserFs::new(&root);
        let store = SourceStore::new(&root);
        let paths = vec![root.join("alias.html").to_string_lossy().into_owned()];
        assert!(parser.collect_source_files(&paths, &store).is_err());
        let paths = vec![root.join("inside.html").to_string_lossy().into_owned()];
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..4)
                .map(|_| scope.spawn(|| parser.collect_source_files(&paths, &store).unwrap()))
                .collect();
            for worker in workers {
                assert_eq!(
                    worker.join().unwrap()[0].content().unwrap().as_str(),
                    "<p class='color:red'>"
                );
            }
        });
        let absent = ParserFs::new(&fixture.path().join("absent"));
        assert!(
            absent
                .collect_source_files(&[], &SourceStore::new(&fixture.path().join("absent")))
                .unwrap()
                .is_empty()
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn literal_capture_needs_search_but_not_directory_list_permission() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = tempdir().unwrap();
        let root = fixture.path().join("root");
        fs::create_dir(&root).unwrap();
        let locked = root.join("search-only");
        fs::create_dir(&locked).unwrap();
        let path = locked.join("input.txt");
        fs::write(&path, "inside").unwrap();
        let original = fs::metadata(&locked).unwrap().permissions();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o111)).unwrap();
        let control = fs::File::open(&locked);
        let result = UnixInputRoot::new(&root)
            .and_then(|authority| Filesystem::read_source_file_rooted(&path, &authority));
        fs::set_permissions(&locked, original).unwrap();
        assert!(
            matches!(control, Err(error) if error.kind() == io::ErrorKind::PermissionDenied),
            "requires a real unprivileged permission control"
        );
        assert_eq!(result.unwrap().content().unwrap().as_str(), "inside");
    }

    #[test]
    fn fifo_open_is_bounded_and_rejected_before_capture() {
        const CHILD: &str = "GRIMOIRE_TEST_FIFO_CAPTURE_ROOT";
        if let Some(path) = std::env::var_os(CHILD) {
            let root = PathBuf::from(path);
            let authority = UnixInputRoot::new(&root).unwrap();
            assert!(matches!(
                Filesystem::read_source_file_rooted(&root.join("fifo"), &authority),
                Err(GrimoireCssError::InvalidInput(_))
            ));
            let path = root.join("replace");
            fs::write(&path, "regular").unwrap();
            let prepared = authority.prepare(&path).unwrap();
            fs::remove_file(&path).unwrap();
            assert!(
                Command::new("/usr/bin/mkfifo")
                    .arg(&path)
                    .status()
                    .unwrap()
                    .success()
            );
            assert!(matches!(
                Filesystem::read_prepared_with_budget(
                    prepared,
                    &crate::core::PROCESS_CAPTURE_BUDGET,
                    &crate::core::metadata_budget::PROCESS_METADATA_BUDGET,
                ),
                Err(GrimoireCssError::InvalidInput(_))
            ));
            println!("FIFO_INITIAL_AND_REPLACEMENT_CHECKED");
            return;
        }
        let fixture = tempdir().unwrap();
        assert!(
            Command::new("/usr/bin/mkfifo")
                .arg(fixture.path().join("fifo"))
                .status()
                .unwrap()
                .success()
        );
        let log_path = fixture.path().join("child.log");
        let log = fs::File::create(&log_path).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "core::filesystem::unix_input_root::tests::fifo_open_is_bounded_and_rejected_before_capture", "--nocapture"])
            .env(CHILD, fixture.path()).stdout(Stdio::from(log.try_clone().unwrap())).stderr(Stdio::from(log)).spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                let log = fs::read_to_string(&log_path).unwrap();
                assert!(status.success(), "{log}");
                assert!(
                    log.contains("FIFO_INITIAL_AND_REPLACEMENT_CHECKED"),
                    "{log}"
                );
                assert!(log.contains("1 passed"), "{log}");
                break;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!(
                    "FIFO capture blocked; killed/reaped the owned child: {}",
                    fs::read_to_string(&log_path).unwrap()
                );
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
