//! Enumerate a checked directory object without reopening its ambient pathname.
use super::{FileIdentity, PreparedInput, UnixInputRoot, changed};
use crate::core::{GrimoireCssError, directory_listing::EntryType, filesystem::InputVersion};
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, openat, statat};
use std::{
    ffi::{CStr, OsStr},
    fs, io,
    os::{fd::AsFd, unix::ffi::OsStrExt},
    path::{Path, PathBuf},
};

pub(crate) struct OpenedDirectory<'root> {
    prepared: PreparedInput<'root>,
    stream: Dir,
    finished: bool,
}

impl UnixInputRoot {
    /// Opens the directory at `path` without following links on the way. A listing of the
    /// canonical parent reported `path` as a directory, so `path` is canonical and is not
    /// resolved again: the opened descriptor gives the identity that the listing is checked
    /// against when it ends. A component replaced by a link since that listing fails the open.
    pub(crate) fn listed_directory(
        &self,
        path: &Path,
    ) -> Result<OpenedDirectory<'_>, GrimoireCssError> {
        let (file, metadata) = self.open_canonical_directory(path, path)?;
        if !metadata.is_dir() {
            return Err(changed(path));
        }
        let prepared = PreparedInput {
            root: self,
            display_path: path.to_owned(),
            canonical: path.to_owned(),
            identity: FileIdentity::of(&metadata),
            version: InputVersion::of(&metadata)?,
            is_directory: true,
            is_regular_file: false,
        };
        self.check_root()?;
        Ok(OpenedDirectory {
            prepared,
            stream: Dir::new(file).map_err(io::Error::from)?,
            finished: false,
        })
    }

    /// Opens `canonical` below this root as a listable directory, each component without
    /// following a link, and returns the descriptor with its metadata.
    fn open_canonical_directory(
        &self,
        display: &Path,
        canonical: &Path,
    ) -> Result<(fs::File, fs::Metadata), GrimoireCssError> {
        self.check_root()?;
        let relative = canonical
            .strip_prefix(&self.path)
            .map_err(|_| self.outside(display))?;
        let leaf = relative.file_name().unwrap_or(OsStr::new("."));
        let directory = self.open_parents(display, relative)?;
        let parent = directory.as_ref().unwrap_or(&self.directory);
        let flags = OFlags::RDONLY
            | OFlags::DIRECTORY
            | OFlags::NOFOLLOW
            | OFlags::CLOEXEC
            | OFlags::NONBLOCK;
        let file = openat(parent, leaf, flags, Mode::empty())
            .map(fs::File::from)
            .map_err(io::Error::from)?;
        let metadata = file.metadata()?;
        Ok((file, metadata))
    }
}

impl<'root> PreparedInput<'root> {
    pub(crate) fn open_directory(self) -> Result<OpenedDirectory<'root>, GrimoireCssError> {
        let (file, metadata) = self
            .root
            .open_canonical_directory(&self.display_path, &self.canonical)?;
        if !metadata.is_dir() || FileIdentity::of(&metadata) != self.identity {
            return Err(changed(&self.display_path));
        }
        self.root.check_root()?;
        let stream = Dir::new(file).map_err(io::Error::from)?;
        Ok(OpenedDirectory {
            prepared: self,
            stream,
            finished: false,
        })
    }
}

/// The type of an entry named `name` in the directory `parent`. A stream that does not report
/// the type is answered by one `lstat` of the entry, relative to the opened directory.
fn entry_type(
    parent: impl AsFd,
    name: &CStr,
    reported: FileType,
) -> Result<EntryType, GrimoireCssError> {
    let file_type = match reported {
        FileType::Unknown => FileType::from_raw_mode(
            statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
                .map_err(io::Error::from)?
                .st_mode,
        ),
        reported => reported,
    };
    Ok(match file_type {
        FileType::RegularFile => EntryType::File,
        FileType::Directory => EntryType::Directory,
        FileType::Symlink => EntryType::Symlink,
        _ => EntryType::Other,
    })
}

impl OpenedDirectory<'_> {
    fn check_completed_identity(&self) -> Result<(), GrimoireCssError> {
        self.prepared.root.check_root()?;
        let metadata = fs::symlink_metadata(&self.prepared.canonical).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                changed(&self.prepared.display_path)
            } else {
                error.into()
            }
        })?;
        if !metadata.is_dir() || FileIdentity::of(&metadata) != self.prepared.identity {
            return Err(changed(&self.prepared.display_path));
        }
        Ok(())
    }

    /// Whether the directory was listed under its canonical path, byte for byte up to trailing
    /// separators. Then the path of each listed entry is the canonical parent plus the name.
    /// `Path` equality is not enough: it ignores `.` components and repeated separators.
    pub(crate) fn listed_under_canonical_path(&self) -> bool {
        let display = self.prepared.display_path.as_os_str().as_bytes();
        let end = display
            .iter()
            .rposition(|&byte| byte != b'/')
            .map_or(display.len().min(1), |last| last + 1);
        display[..end] == *self.prepared.canonical.as_os_str().as_bytes()
    }

    /// The listed paths without their types.
    pub(crate) fn paths(self) -> impl Iterator<Item = Result<PathBuf, GrimoireCssError>> {
        self.map(|entry| entry.map(|(path, _)| path))
    }
}

impl Iterator for OpenedDirectory<'_> {
    type Item = Result<(PathBuf, EntryType), GrimoireCssError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        loop {
            match self.stream.next() {
                Some(Ok(entry)) => {
                    let name = entry.file_name();
                    if name.to_bytes() == b"." || name.to_bytes() == b".." {
                        continue;
                    }
                    let kind = self
                        .stream
                        .fd()
                        .map_err(|error| io::Error::from(error).into())
                        .and_then(|parent| entry_type(parent, name, entry.file_type()));
                    let path = self
                        .prepared
                        .display_path
                        .join(OsStr::from_bytes(name.to_bytes()));
                    if kind.is_err() {
                        self.finished = true;
                    }
                    return Some(kind.map(|kind| (path, kind)));
                }
                Some(Err(error)) => {
                    self.finished = true;
                    return Some(Err(io::Error::from(error).into()));
                }
                None => {
                    self.finished = true;
                    return self.check_completed_identity().err().map(Err);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{UnixInputRoot, parser::ParserFs, source_store::SourceStore};
    use std::{
        os::unix::fs::{PermissionsExt, symlink},
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    use tempfile::tempdir;

    #[test]
    fn opened_listing_preserves_names_and_in_root_aliases() {
        let fixture = tempdir().unwrap();
        let root = fixture.path().join("root[1]-🧙");
        fs::create_dir_all(root.join("tree")).unwrap();
        for name in ["a.txt", "z[1]-🧙.txt"] {
            fs::write(root.join("tree").join(name), "\"color:red\"").unwrap();
        }
        fs::hard_link(root.join("tree/a.txt"), root.join("tree/hardlink")).unwrap();
        symlink("tree", root.join("alias")).unwrap();
        let authority = UnixInputRoot::new(&root).unwrap();
        let mut paths = authority
            .prepare(&root.join("alias"))
            .unwrap()
            .open_directory()
            .unwrap()
            .paths()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        paths.sort();
        assert_eq!(
            paths,
            ["a.txt", "hardlink", "z[1]-🧙.txt"].map(|name| root.join("alias").join(name))
        );
        let root_entries = authority
            .prepare(&root)
            .unwrap()
            .open_directory()
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(root_entries.len(), 2, "dot and dot-dot must not be yielded");
        symlink(fixture.path(), root.join("outside")).unwrap();
        assert!(authority.prepare(&root.join("outside")).is_err());
    }

    #[test]
    fn prepared_listing_rejects_symlink_ancestor_and_identity_substitution() {
        for change in ["target", "ancestor", "identity"] {
            let fixture = tempdir().unwrap();
            let root = fixture.path().join("root");
            let selected = root.join("tree/selected");
            let outside = fixture.path().join("outside/selected");
            fs::create_dir_all(&selected).unwrap();
            fs::create_dir_all(&outside).unwrap();
            fs::write(outside.join("OUTSIDE_SENTINEL"), "outside").unwrap();
            let authority = UnixInputRoot::new(&root).unwrap();
            let prepared = authority.prepare(&selected).unwrap();
            if change == "ancestor" {
                fs::rename(root.join("tree"), root.join("kept")).unwrap();
                symlink(fixture.path().join("outside"), root.join("tree")).unwrap();
            } else {
                fs::rename(&selected, root.join("kept")).unwrap();
                if change == "target" {
                    symlink(&outside, &selected).unwrap();
                } else {
                    fs::create_dir(&selected).unwrap();
                    fs::write(selected.join("OUTSIDE_SENTINEL"), "replacement").unwrap();
                }
            }
            assert!(
                fs::read_dir(&selected)
                    .unwrap()
                    .any(|entry| entry.unwrap().file_name() == "OUTSIDE_SENTINEL"),
                "actual ambient listing must expose the substituted marker"
            );
            let result = prepared.open_directory();
            if change == "identity" {
                assert!(matches!(
                    result,
                    Err(GrimoireCssError::SourceChanged { .. })
                ));
            } else {
                assert!(result.is_err());
            }
        }
    }

    #[test]
    fn completed_listing_rejects_replaced_directory_or_root() {
        for replace_root in [false, true] {
            let fixture = tempdir().unwrap();
            let root = fixture.path().join("root");
            let selected = root.join("selected");
            fs::create_dir_all(&selected).unwrap();
            fs::write(selected.join("original"), "\"color:red\"").unwrap();
            let authority = UnixInputRoot::new(&root).unwrap();
            let mut opened = authority
                .prepare(&selected)
                .unwrap()
                .open_directory()
                .unwrap();
            if replace_root {
                fs::rename(&root, fixture.path().join("kept")).unwrap();
                fs::create_dir_all(&selected).unwrap();
            } else {
                fs::rename(&selected, root.join("kept")).unwrap();
                fs::create_dir(&selected).unwrap();
            }
            fs::write(selected.join("replacement"), "\"color:blue\"").unwrap();
            assert!(matches!(
                opened.by_ref().collect::<Result<Vec<_>, _>>(),
                Err(GrimoireCssError::SourceChanged { .. })
            ));
            assert!(
                opened.next().is_none(),
                "completed/error stream must remain fused"
            );
        }
    }

    #[test]
    fn enumeration_requires_list_permission_and_propagates_permission_error() {
        let fixture = tempdir().unwrap();
        let selected = fixture.path().join("search-only");
        fs::create_dir(&selected).unwrap();
        fs::write(selected.join("input"), "\"color:red\"").unwrap();
        let authority = UnixInputRoot::new(fixture.path()).unwrap();
        let original = fs::metadata(&selected).unwrap().permissions();
        fs::set_permissions(&selected, fs::Permissions::from_mode(0o111)).unwrap();
        let result = authority.prepare(&selected).unwrap().open_directory();
        fs::set_permissions(&selected, original).unwrap();
        assert!(
            matches!(result, Err(GrimoireCssError::Io(error)) if error.kind() == io::ErrorKind::PermissionDenied)
        );
    }

    #[test]
    fn actual_parser_cycles_terminate_with_sorted_alias_order_and_fresh_visits() {
        const CHILD: &str = "GRIMOIRE_TEST_DIRECTORY_CYCLE_ROOT";
        if let Some(root) = std::env::var_os(CHILD) {
            let root = PathBuf::from(root);
            let parser = ParserFs::new(&root);
            let paths = vec![
                root.to_string_lossy().into_owned(),
                root.join("real").to_string_lossy().into_owned(),
            ];
            for _ in 0..2 {
                let sources = parser
                    .collect_source_files(&paths, &SourceStore::new(&root))
                    .unwrap();
                let single = parser.classes_from_sources(&sources).unwrap();
                let tokens: Vec<_> = single
                    .iter()
                    .flat_map(|(_, classes)| classes.iter().map(|(text, _)| text.as_str()))
                    .collect();
                assert_eq!(tokens, ["color:red", "color:blue", "color:green"]);
                let names: Vec<_> = single
                    .iter()
                    .map(|(source, _)| {
                        source
                            .path()
                            .unwrap()
                            .strip_prefix(&root)
                            .unwrap()
                            .to_owned()
                    })
                    .collect();
                assert_eq!(
                    names,
                    ["a-alias/a.html", "a-alias/z.html", "z-other/b.html"].map(PathBuf::from)
                );
                let multiple = sources
                    .iter()
                    .inspect(|source| {
                        parser
                            .classes_from_source(source, &mut Default::default())
                            .unwrap();
                    })
                    .collect::<Vec<_>>();
                let names: Vec<_> = multiple
                    .iter()
                    .map(|source| {
                        source
                            .path()
                            .unwrap()
                            .strip_prefix(&root)
                            .unwrap()
                            .to_owned()
                    })
                    .collect();
                assert_eq!(
                    names,
                    [
                        "a-alias/a.html",
                        "a-alias/z.html",
                        "hardlink.html",
                        "z-other/b.html"
                    ]
                    .map(PathBuf::from)
                );
            }
            println!("DIRECTORY_CYCLE_ORDER_AND_FRESH_COLLECTIONS_CHECKED");
            return;
        }
        let fixture = tempdir().unwrap();
        let root = fixture.path().join("root");
        fs::create_dir_all(root.join("real")).unwrap();
        fs::create_dir(root.join("z-other")).unwrap();
        for (name, token) in [
            ("real/a.html", "\"color:red\""),
            ("real/z.html", "\"color:blue\""),
            ("z-other/b.html", "\"color:green\""),
        ] {
            fs::write(root.join(name), token).unwrap();
        }
        fs::hard_link(root.join("real/a.html"), root.join("hardlink.html")).unwrap();
        symlink("real", root.join("a-alias")).unwrap();
        symlink("../real", root.join("real/loop")).unwrap();
        let mut repeated = root.join("real");
        let canonical = fs::canonicalize(&repeated).unwrap();
        for _ in 0..16 {
            repeated.push("loop");
            assert_eq!(fs::canonicalize(&repeated).unwrap(), canonical);
            assert!(
                fs::read_dir(&repeated).unwrap().next().is_some(),
                "ambient recursive listing repeats the same directory"
            );
        }
        let log_path = fixture.path().join("child.log");
        let log = fs::File::create(&log_path).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "core::filesystem::unix_input_root::directory::tests::actual_parser_cycles_terminate_with_sorted_alias_order_and_fresh_visits", "--nocapture"])
            .env(CHILD, &root).stdout(Stdio::from(log.try_clone().unwrap())).stderr(Stdio::from(log)).spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                let log = fs::read_to_string(&log_path).unwrap();
                assert!(status.success(), "{log}");
                assert!(
                    log.contains("1 passed")
                        && log.contains("DIRECTORY_CYCLE_ORDER_AND_FRESH_COLLECTIONS_CHECKED"),
                    "{log}"
                );
                break;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!(
                    "directory cycle child timed out and was killed/reaped: {}",
                    fs::read_to_string(&log_path).unwrap()
                );
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn listed_directory_never_follows_a_replaced_component() {
        for replaced in ["leaf", "ancestor"] {
            let fixture = tempdir().unwrap();
            let base = fs::canonicalize(fixture.path()).unwrap();
            let root = base.join("root");
            let leaf = root.join("tree/leaf");
            fs::create_dir_all(&leaf).unwrap();
            fs::write(leaf.join("inside.html"), "").unwrap();
            fs::create_dir_all(base.join("outside/leaf")).unwrap();
            fs::write(base.join("outside/OUTSIDE_SENTINEL"), "").unwrap();
            fs::write(base.join("outside/leaf/OUTSIDE_SENTINEL"), "").unwrap();
            let authority = UnixInputRoot::new(&root).unwrap();
            let listed = authority
                .listed_directory(&leaf)
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            assert_eq!(listed, [(leaf.join("inside.html"), EntryType::File)]);
            let target = if replaced == "leaf" {
                fs::remove_dir_all(&leaf).unwrap();
                leaf.clone()
            } else {
                fs::remove_dir_all(root.join("tree")).unwrap();
                root.join("tree")
            };
            symlink(base.join("outside"), &target).unwrap();
            let opened = authority.listed_directory(&leaf);
            assert!(
                opened.is_err(),
                "{replaced}: a replaced component was followed"
            );
        }
    }

    #[test]
    fn unreported_entry_types_are_settled_without_following_links() {
        let fixture = tempdir().unwrap();
        let root = fs::canonicalize(fixture.path()).unwrap();
        fs::create_dir(root.join("directory")).unwrap();
        fs::write(root.join("file"), "").unwrap();
        symlink("directory", root.join("link")).unwrap();
        let fifo = Command::new("/usr/bin/mkfifo")
            .arg(root.join("fifo"))
            .status()
            .unwrap();
        assert!(fifo.success());
        let directory = fs::File::open(&root).unwrap();
        for (name, expected) in [
            (c"directory", EntryType::Directory),
            (c"file", EntryType::File),
            (c"link", EntryType::Symlink),
            (c"fifo", EntryType::Other),
        ] {
            assert_eq!(
                entry_type(&directory, name, FileType::Unknown).unwrap(),
                expected
            );
        }
        // A reported type is taken as reported.
        assert_eq!(
            entry_type(&directory, c"link", FileType::Directory).unwrap(),
            EntryType::Directory
        );
        assert!(entry_type(&directory, c"missing", FileType::Unknown).is_err());
    }
}
