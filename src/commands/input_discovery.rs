//! `init` finds the source files of a project and writes
//! them as explicit globs, one for each top-level directory and extension.
use crate::core::{GrimoireCssError, input_paths::implicit_input_name_allowed};
use glob::{MatchOptions, Pattern};
use std::{collections::BTreeSet, fs, io, path::Path};

const MAX_ENTRIES: usize = 100_000;
const MAX_DEPTH: usize = 64;
/// Skipped at the top level: Grimoire's own files and usual output folders.
const SKIPPED_TOP_DIRECTORIES: &[&str] =
    &["grimoire", "dist", "build", "out", "target", "coverage"];
/// Styles, text documents, lock files, data and config files, and binary files (lowercase). A document
/// shows spell forms as text, also incorrect ones, so it is not a page.
const SKIPPED_EXTENSIONS: &[&str] = &[
    "css", "scss", "sass", "less", "styl", //
    "md", "markdown", "rst", "adoc", "txt", //
    "lock", "lockb", //
    "json", "yaml", "yml", "toml", "map", "log", //
    "png", "jpg", "jpeg", "gif", "webp", "avif", "ico", "bmp", "tif", "tiff", "psd", //
    "woff", "woff2", "ttf", "otf", "eot", //
    "mp3", "mp4", "wav", "ogg", "webm", "mov", "avi", "flac", //
    "zip", "gz", "tgz", "bz2", "xz", "7z", "rar", "tar", //
    "pdf", "wasm", "exe", "dll", "so", "dylib", "bin", "o", "a", "class", "jar", "pyc",
];
const OPTIONS: MatchOptions = MatchOptions {
    case_sensitive: true,
    require_literal_separator: true,
    require_literal_leading_dot: false,
};

/// Returns the input globs for the source files under `root`, root files first: `["*.html", "src/**/*.tsx"]`.
pub(crate) fn discover_input_paths(root: &Path) -> Result<Vec<String>, GrimoireCssError> {
    let ignore = Ignore::read(root)?;
    // (top-level directory, or "" for root files; extension). Memory does not grow with the file count.
    let mut found = BTreeSet::<(String, String)>::new();
    let mut entries = 0usize;
    let mut pending = vec![(root.to_path_buf(), String::new(), 0usize)];
    while let Some((directory, relative, depth)) = pending.pop() {
        for entry in fs::read_dir(&directory).map_err(|error| context(&directory, error))? {
            let entry = entry.map_err(|error| context(&directory, error))?;
            entries += 1;
            if entries > MAX_ENTRIES || depth > MAX_DEPTH {
                return Err(GrimoireCssError::InvalidInput(format!(
                    "init stopped: the folder has more than {MAX_ENTRIES} entries or {MAX_DEPTH} folder levels \
outside the skipped folders. Run \"grimoire_css init\" and write \"inputPaths\" by hand."
                )));
            }
            // A name that is not UTF-8 cannot be written to the config.
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !implicit_input_name_allowed(name.as_ref()) {
                continue;
            }
            // Symbolic links are not followed: `file_type` does not read through them.
            let file_type = entry
                .file_type()
                .map_err(|error| context(&entry.path(), error))?;
            let path = if relative.is_empty() {
                name.clone()
            } else {
                format!("{relative}/{name}")
            };
            if ignore.ignores(&path, &name, file_type.is_dir()) {
                continue;
            }
            if file_type.is_dir() {
                let skipped = depth == 0 && SKIPPED_TOP_DIRECTORIES.contains(&name.as_str());
                if !skipped {
                    pending.push((entry.path(), path, depth + 1));
                }
            } else if file_type.is_file() {
                let Some(extension) = Path::new(&name).extension().and_then(|e| e.to_str()) else {
                    continue;
                };
                if SKIPPED_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str()) {
                    continue;
                }
                let top = relative.split('/').next().unwrap_or_default();
                found.insert((top.to_owned(), extension.to_owned()));
            }
        }
    }
    Ok(found
        .into_iter()
        .map(|(directory, extension)| {
            let extension = Pattern::escape(&extension);
            if directory.is_empty() {
                format!("*.{extension}")
            } else {
                format!("{}/**/*.{extension}", Pattern::escape(&directory))
            }
        })
        .collect())
}

fn context(path: &Path, error: io::Error) -> GrimoireCssError {
    io::Error::new(error.kind(), format!("{}: {error}", path.display())).into()
}

/// The rules of the root `.gitignore` that Grimoire reads. Negation (`!`) is not supported.
struct Ignore {
    rules: Vec<Rule>,
}

struct Rule {
    pattern: Pattern,
    /// `build/` matches only a directory.
    directory_only: bool,
    /// A `/` at the start or in the middle: the pattern is a path from the root, not a name at any depth.
    anchored: bool,
}

impl Ignore {
    fn read(root: &Path) -> Result<Self, GrimoireCssError> {
        let path = root.join(".gitignore");
        match fs::read_to_string(&path) {
            Ok(text) => Ok(Self::parse(&text)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self { rules: Vec::new() }),
            Err(error) => Err(context(&path, error)),
        }
    }

    fn parse(text: &str) -> Self {
        let rules = text
            .lines()
            .map(str::trim_end)
            .filter(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with('!'))
            .filter_map(|line| {
                let (line, directory_only) = match line.strip_suffix('/') {
                    Some(line) => (line, true),
                    None => (line, false),
                };
                let anchored = line.contains('/');
                let line = line.strip_prefix('/').unwrap_or(line);
                // A pattern that `glob` cannot read ignores nothing.
                let pattern = Pattern::new(line).ok()?;
                Some(Rule {
                    pattern,
                    directory_only,
                    anchored,
                })
            })
            .collect();
        Self { rules }
    }

    fn ignores(&self, path: &str, name: &str, is_directory: bool) -> bool {
        self.rules.iter().any(|rule| {
            (is_directory || !rule.directory_only)
                && rule
                    .pattern
                    .matches_with(if rule.anchored { path } else { name }, OPTIONS)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn discover(files: &[&str], gitignore: Option<&str>) -> Vec<String> {
        let root = tempfile::tempdir().unwrap();
        for file in files {
            let path = root.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        if let Some(text) = gitignore {
            fs::write(root.path().join(".gitignore"), text).unwrap();
        }
        discover_input_paths(root.path()).unwrap()
    }

    #[test]
    fn globs_follow_top_level_directories_and_extensions() {
        let found = discover(
            &[
                "index.html",
                "about.html",
                "src/App.tsx",
                "src/ui/Button.tsx",
                "src/main.ts",
                "docs/a.mdx",
            ],
            None,
        );
        assert_eq!(
            found,
            ["*.html", "docs/**/*.mdx", "src/**/*.ts", "src/**/*.tsx"]
        );
    }

    #[test]
    fn skipped_folders_and_files_give_no_inputs() {
        let found = discover(
            &[
                "node_modules/x/index.js",
                "src/node_modules/y/index.js",
                "dist/styles.css",
                "dist/page.html",
                "grimoire/AGENTS.md",
                ".cache/a.html",
                ".env",
                "Makefile",
                "styles.css",
                "package.json",
                "package-lock.json",
                "logo.png",
                "font.woff2",
                "README.md",
                "docs/guide.markdown",
                "docs/guide.rst",
                "docs/guide.adoc",
                "notes.txt",
                "src/a.vue",
            ],
            None,
        );
        assert_eq!(found, ["src/**/*.vue"]);
    }

    #[test]
    fn gitignore_names_paths_and_directories_are_skipped() {
        let found = discover(
            &[
                "a.html",
                "gen/b.html",
                "src/tmp/c.jsx",
                "src/d.jsx",
                "notes.mdx",
                "docs/notes.mdx/x.vue",
            ],
            Some("# comment\n\ngen/\n/src/tmp\nnotes.mdx\n!a.html\n"),
        );
        // `notes.mdx` is a name at any depth; a directory named `notes.mdx` matches it too.
        assert_eq!(found, ["*.html", "src/**/*.jsx"]);
    }

    #[test]
    fn an_empty_folder_has_no_inputs() {
        assert!(discover(&[], None).is_empty());
    }

    #[test]
    fn glob_characters_in_names_are_escaped() {
        assert_eq!(
            discover(&["[app]/page.html"], None),
            ["[[]app[]]/**/*.html"]
        );
    }

    #[test]
    fn discovered_globs_match_their_files() {
        for (glob, file) in [
            ("src/**/*.tsx", "src/App.tsx"),
            ("src/**/*.tsx", "src/ui/a/B.tsx"),
        ] {
            assert!(
                Pattern::new(glob).unwrap().matches_with(file, OPTIONS),
                "{glob} {file}"
            );
        }
    }
}
