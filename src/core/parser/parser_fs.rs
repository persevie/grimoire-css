//! Discover filesystem inputs and collect classes from captured sources.

#[cfg(test)]
use super::Parser;
use crate::core::source_store::{DiscoveryKind, SourceStore};
#[cfg(test)]
use crate::core::source_store::{SourceId, SourceRole};
use crate::core::{
    GrimoireCssError,
    artifact_manifest::ArtifactExclusions,
    directory_listing::{DirectoryListing, ListedPath},
    input_paths::{Found, implicit_input_path_allowed, listed_kind, resolve_pattern_excluding},
};
#[cfg(test)]
use crate::core::{SourceFile, input_paths::resolve_pattern_in_store};
#[cfg(test)]
use std::sync::Arc;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SourcePath {
    pub path: PathBuf,
    pub canonical: PathBuf,
    pub literal: bool,
    pub missing: bool,
}

#[cfg(test)]
type Span = (usize, usize);
#[cfg(test)]
type ClassWithSpan = (String, Span);
#[cfg(test)]
type ClassesWithSpans = Vec<ClassWithSpan>;

#[cfg(test)]
type SingleOutputFileClasses = (Arc<SourceFile>, ClassesWithSpans);

/// `ParserFs` extends the base `Parser` with filesystem-specific functionality.
/// It handles file reading, directory traversal, and path resolution.
pub struct ParserFs {
    current_dir: PathBuf,
    #[cfg(test)]
    base_parser: Parser,
}

#[derive(Default)]
struct SourceDiscovery {
    paths: Vec<SourcePath>,
    seen: HashMap<PathBuf, usize>,
    directories: HashSet<PathBuf>,
    exclude_implicit_inputs: bool,
}

impl ParserFs {
    /// Metadata-only membership; retain first eligible canonical rank/provenance. A pattern walk
    /// may list directories ahead of itself on up to `jobs` threads.
    pub(crate) fn discover_sources(
        &self,
        patterns: &[String],
        store: &SourceStore,
        exclusions: &ArtifactExclusions,
        exclude_implicit_inputs: bool,
        jobs: usize,
    ) -> Result<Vec<SourcePath>, GrimoireCssError> {
        store.check_root()?;
        let mut discovery = SourceDiscovery {
            exclude_implicit_inputs,
            ..SourceDiscovery::default()
        };
        for pattern in patterns {
            let literal = !pattern.contains(['*', '?', '[', ']']);
            let path = self.current_dir.join(pattern);
            if literal && !path.try_exists()? {
                let canonical = crate::core::output_plan::location(&std::path::absolute(&path)?)?;
                if exclusions.contains(&path, &canonical)? {
                    return Err(GrimoireCssError::OutputConflict { path, owners: None });
                }
                if let Some(&rank) = discovery.seen.get(&canonical) {
                    discovery.paths[rank].literal = true;
                } else {
                    discovery
                        .seen
                        .insert(canonical.clone(), discovery.paths.len());
                    discovery.paths.push(SourcePath {
                        path,
                        canonical,
                        literal: true,
                        missing: true,
                    });
                }
                continue;
            }
            let (paths, mut metadata) = resolve_pattern_excluding(
                &self.current_dir,
                store,
                pattern,
                exclusions,
                exclude_implicit_inputs,
                jobs,
            )?;
            for path in paths {
                // The resolver applied the exclusions to every path of a wildcard pattern.
                let found = match (metadata.take(), path.found) {
                    (Some(metadata), _) => Some((metadata.canonical, metadata.kind, false)),
                    (None, Found::Listed(kind)) => Some((path.path.to_path_buf(), kind, true)),
                    (None, Found::Resolve) => None,
                };
                let path = Candidate {
                    path: &path.path,
                    found,
                    literal,
                    checked: true,
                };
                self.discover_path(path, store, exclusions, &mut discovery)?;
            }
        }
        Ok(discovery.paths)
    }

    /// Adds `path` to the membership: a file once per canonical path, a directory with every
    /// file below it. `found` holds the canonical path, the kind, and whether a listing of a
    /// canonical directory gave them; without it the path is classified and resolved here.
    fn discover_path(
        &self,
        candidate: Candidate<'_>,
        store: &SourceStore,
        exclusions: &ArtifactExclusions,
        discovery: &mut SourceDiscovery,
    ) -> Result<(), GrimoireCssError> {
        let Candidate {
            path,
            found,
            literal,
            checked,
        } = candidate;
        let (canonical, kind, listed) = match found {
            Some(found) => found,
            None => {
                let kind = if path.is_file() {
                    DiscoveryKind::RegularFile
                } else if path.is_dir() {
                    DiscoveryKind::Directory
                } else {
                    return Err(GrimoireCssError::InvalidPath(path.display().to_string()));
                };
                (store.discovery_info(path)?.0, kind, false)
            }
        };
        if kind == DiscoveryKind::Other {
            return Err(GrimoireCssError::InvalidPath(path.display().to_string()));
        }
        if !checked && exclusions.contains(path, &canonical)? {
            return if literal {
                Err(GrimoireCssError::OutputConflict {
                    path: path.to_owned(),
                    owners: None,
                })
            } else {
                Ok(())
            };
        }
        if kind == DiscoveryKind::RegularFile {
            if let Some(&rank) = discovery.seen.get(&canonical) {
                discovery.paths[rank].literal |= literal;
            } else {
                discovery
                    .seen
                    .insert(canonical.clone(), discovery.paths.len());
                discovery.paths.push(SourcePath {
                    path: path.to_owned(),
                    canonical,
                    literal,
                    missing: false,
                });
            }
            return Ok(());
        }
        let Some(entries) =
            Self::directory_entries(path, &canonical, listed, &mut discovery.directories, store)?
        else {
            return Ok(());
        };
        for entry in entries {
            let listed_type = entry.kind.expect("listed entry type");
            if discovery.exclude_implicit_inputs
                && !implicit_input_path_allowed(&entry.path, listed_type)
            {
                continue;
            }
            let found =
                listed_kind(store, &entry).map(|kind| (entry.path.to_path_buf(), kind, true));
            let entry = Candidate {
                path: &entry.path,
                found,
                literal: false,
                checked: false,
            };
            self.discover_path(entry, store, exclusions, discovery)?;
        }
        Ok(())
    }

    /// Resolve relative input paths from `current_dir`.
    pub fn new(current_dir: &Path) -> Self {
        Self {
            current_dir: current_dir.to_path_buf(),
            #[cfg(test)]
            base_parser: Parser::new(),
        }
    }

    /// Configure scroll recognition for all filesystem collection modes.
    #[cfg(test)]
    pub fn with_scrolls(
        mut self,
        scrolls: &Option<std::collections::HashMap<String, crate::core::ScrollDefinition>>,
    ) -> Self {
        self.base_parser = self.base_parser.with_scrolls(scrolls);
        self
    }

    /// Discover one project's ordered membership and capture it in the build store.
    #[cfg(test)]
    pub(crate) fn collect_source_files(
        &self,
        input_paths: &[String],
        store: &SourceStore,
    ) -> Result<Vec<Arc<SourceFile>>, GrimoireCssError> {
        let mut sources = Vec::new();
        self.visit_source_files(input_paths, store, &mut |_, source| {
            sources.push(source);
            Ok(())
        })?;
        Ok(sources)
    }

    /// Visit each canonical source before capturing the next source payload.
    #[cfg(test)]
    pub(crate) fn visit_source_files(
        &self,
        input_paths: &[String],
        store: &SourceStore,
        visit: &mut impl FnMut(SourceId, Arc<SourceFile>) -> Result<(), GrimoireCssError>,
    ) -> Result<(), GrimoireCssError> {
        store.check_root()?;
        let mut seen = HashSet::new();
        let mut directories = HashSet::new();
        for pattern in input_paths {
            for path in resolve_pattern_in_store(&self.current_dir, store, pattern)? {
                self.capture_source_path(&path.path, store, visit, &mut seen, &mut directories)?;
            }
        }
        Ok(())
    }

    #[cfg(test)]
    fn capture_source_path(
        &self,
        path: &Path,
        store: &SourceStore,
        visit: &mut impl FnMut(SourceId, Arc<SourceFile>) -> Result<(), GrimoireCssError>,
        seen: &mut HashSet<SourceId>,
        directories: &mut HashSet<PathBuf>,
    ) -> Result<(), GrimoireCssError> {
        if path.is_file() {
            let (id, source) = store.capture(path, SourceRole::Project)?;
            if seen.insert(id) {
                visit(id, source)?;
            }
        } else if path.is_dir() {
            let entries = Self::directory_entries(path, path, false, directories, store)?;
            for entry in entries.into_iter().flatten() {
                self.capture_source_path(&entry.path, store, visit, seen, directories)?;
            }
        } else {
            return Err(GrimoireCssError::InvalidPath(
                path.to_string_lossy().into_owned(),
            ));
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn classes_from_sources(
        &self,
        sources: &[Arc<SourceFile>],
    ) -> Result<Vec<SingleOutputFileClasses>, GrimoireCssError> {
        let mut results = Vec::new();
        let mut seen = HashSet::new();
        for source in sources {
            let classes = self.classes_from_source(source, &mut seen)?;
            if !classes.is_empty() {
                results.push((source.clone(), classes));
            }
        }
        Ok(results)
    }

    #[cfg(test)]
    pub(crate) fn classes_from_source(
        &self,
        source: &Arc<SourceFile>,
        seen: &mut HashSet<String>,
    ) -> Result<ClassesWithSpans, GrimoireCssError> {
        let mut classes = Vec::new();
        self.base_parser
            .collect_candidates(
                source.content().expect("captured source text").as_str(),
                &mut classes,
                seen,
            )
            .map_err(|error| error.with_source(source.clone()))?;
        Ok(classes)
    }

    /// Lists a found directory once per canonical path. Like every directory input, it must lie
    /// in the primary root. A path that a listing of a canonical directory reported (`listed`)
    /// is opened as it is; any other is resolved again.
    fn directory_entries(
        path: &Path,
        canonical: &Path,
        listed: bool,
        visited_directories: &mut HashSet<PathBuf>,
        store: &SourceStore,
    ) -> Result<Option<DirectoryListing<ListedPath>>, GrimoireCssError> {
        #[cfg(unix)]
        {
            let root = store.authority()?;
            if listed {
                if !canonical.starts_with(root.path()) {
                    return Err(root.outside(path));
                }
                if !visited_directories.insert(canonical.to_owned()) {
                    return Ok(None);
                }
                return store.collect_listed(root.listed_directory(path)?).map(Some);
            }
            let prepared = root.prepare(path)?;
            if !visited_directories.insert(prepared.canonical_path().to_owned()) {
                return Ok(None);
            }
            store.collect_listed(prepared.open_directory()?).map(Some)
        }
        #[cfg(not(unix))]
        {
            let _ = (canonical, listed, visited_directories);
            store.listed_entries(path).map(Some)
        }
    }
}

/// A path for the membership.
struct Candidate<'a> {
    path: &'a Path,
    /// The canonical path, the kind, and whether a listing of a canonical directory gave them.
    /// `None` when the path is classified and resolved by the membership.
    found: Option<(PathBuf, DiscoveryKind, bool)>,
    literal: bool,
    /// The resolver already tested the path against the exclusions.
    checked: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self};
    use tempfile::tempdir;

    #[test]
    fn captured_source_extraction_preserves_literal_groups() {
        let temp_dir = tempdir().unwrap();
        let test_file = temp_dir.path().join("test.html");
        fs::write(
            &test_file,
            r#"<div class="test1 test2"></div><div className="test3"></div>"#,
        )
        .unwrap();

        let parser = ParserFs::new(temp_dir.path());
        let result = parser
            .collect_source_files(
                &[test_file.to_str().unwrap().to_string()],
                &SourceStore::new(temp_dir.path()),
            )
            .and_then(|sources| parser.classes_from_sources(&sources));

        assert!(result.is_ok());
        let results = result.unwrap();
        assert_eq!(results.len(), 1);
        let (source, classes) = &results[0];
        assert_eq!(source.path(), Some(test_file.as_path()));
        assert_eq!(classes.len(), 3);

        let class_names: Vec<String> = classes.iter().map(|(n, _)| n.clone()).collect();
        assert!(class_names.contains(&"test1".to_string()));
        assert!(class_names.contains(&"test2".to_string()));
        assert!(class_names.contains(&"test3".to_string()));
    }

    #[test]
    fn per_file_extraction_keeps_separate_class_contributions() {
        let temp_dir = tempdir().unwrap();
        let test_file1 = temp_dir.path().join("test1.html");
        let test_file2 = temp_dir.path().join("test2.html");

        fs::write(&test_file1, r#"<div class="file1-class"></div>"#).unwrap();
        fs::write(&test_file2, r#"<div class="file2-class"></div>"#).unwrap();

        let parser = ParserFs::new(temp_dir.path());
        let output_dir = temp_dir.path().join("output");
        fs::create_dir(&output_dir).unwrap();

        let result = parser
            .collect_source_files(
                &[
                    test_file1.to_str().unwrap().to_string(),
                    test_file2.to_str().unwrap().to_string(),
                ],
                &SourceStore::new(temp_dir.path()),
            )
            .and_then(|sources| {
                sources
                    .iter()
                    .map(|source| parser.classes_from_source(source, &mut HashSet::new()))
                    .collect::<Result<Vec<_>, _>>()
            });

        assert!(result.is_ok());
        let outputs = result.unwrap();
        assert_eq!(outputs.len(), 2);

        // Check first file output
        let classes1 = &outputs[0];
        assert_eq!(classes1.len(), 1);
        assert_eq!(classes1[0].0, "file1-class");

        // Check second file output
        let classes2 = &outputs[1];
        assert_eq!(classes2.len(), 1);
        assert_eq!(classes2[0].0, "file2-class");
    }

    #[test]
    fn test_collect_from_directory() {
        let temp_dir = tempdir().unwrap();
        let sub_dir = temp_dir.path().join("subdir");
        fs::create_dir(&sub_dir).unwrap();

        fs::write(
            sub_dir.join("test.html"),
            r#"<div class="nested-class"></div>"#,
        )
        .unwrap();

        let parser = ParserFs::new(temp_dir.path());
        let result = parser
            .collect_source_files(
                &[sub_dir.to_str().unwrap().to_string()],
                &SourceStore::new(temp_dir.path()),
            )
            .and_then(|sources| parser.classes_from_sources(&sources));

        assert!(result.is_ok());
        let results = result.unwrap();
        assert_eq!(results.len(), 1);
        let (_, classes) = &results[0];
        assert_eq!(classes.len(), 1);
        assert_eq!(classes[0].0, "nested-class");
    }

    #[test]
    fn test_invalid_path() {
        let temp_dir = tempdir().unwrap();
        let parser = ParserFs::new(temp_dir.path());
        let result = parser.collect_source_files(
            &["nonexistent.html".to_string()],
            &SourceStore::new(temp_dir.path()),
        );
        let error = result.unwrap_err();
        assert!(
            matches!(&error, GrimoireCssError::Io(io) if io.kind() == std::io::ErrorKind::NotFound)
        );
        assert!(error.to_string().contains("nonexistent.html"));
    }

    #[test]
    fn test_empty_input() {
        let temp_dir = tempdir().unwrap();
        fs::write(temp_dir.path().join("empty.html"), "").unwrap();
        let parser = ParserFs::new(temp_dir.path());
        let result = parser
            .collect_source_files(
                &["empty.html".to_string()],
                &SourceStore::new(temp_dir.path()),
            )
            .and_then(|sources| parser.classes_from_sources(&sources));
        assert!(result.is_ok());
        assert_eq!(result.unwrap().len(), 0);
    }

    #[test]
    fn captured_source_list_deduplicates_tokens_across_files() {
        let temp_dir = tempdir().unwrap();
        let a = temp_dir.path().join("a.html");
        let b = temp_dir.path().join("b.html");

        // Same token appears in both files.
        fs::write(&a, r#"<div class="height:10px"></div>"#).unwrap();
        fs::write(&b, r#"<div class="height:10px"></div>"#).unwrap();

        let parser = ParserFs::new(temp_dir.path());
        let input_paths = vec!["a.html".to_string(), "b.html".to_string()];

        let results = parser
            .collect_source_files(&input_paths, &SourceStore::new(temp_dir.path()))
            .and_then(|sources| parser.classes_from_sources(&sources))
            .unwrap();

        // Dedup is global across all inputs in single-output mode.
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].0.path(), Some(a.as_path()));
        assert_eq!(results[0].1.len(), 1);
        assert_eq!(results[0].1[0].0, "height:10px".to_string());
    }
}
