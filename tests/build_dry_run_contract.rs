//! `build --dry-run` runs the build without changing a file.

use grimoire_css_lib::{BuildOptions, build_with};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};
use tempfile::{TempDir, tempdir};

const PAGE: &str = "<!doctype html><html><head>\n\
<link rel=\"stylesheet\" href=\"dist/base.css\">\n\
<link rel=\"stylesheet\" href=\"dist/styles.css\">\n\
</head><body>\n\
<p class=\"color:red color:blue tablet__gap:4px md__{:hover}padding:8px\">x</p>\n\
</body></html>\n";

fn project(page: &str, extra: Value) -> TempDir {
    let root = tempdir().unwrap();
    let config_path = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    fs::write(root.path().join("index.html"), page).unwrap();
    let mut config = json!({
        "projects": [{"inputPaths": ["index.html"], "output": "dist/styles.css"}],
        "shared": [{"output": "dist/base.css", "reset": true}]
    });
    for (key, value) in extra.as_object().unwrap() {
        config[key] = value.clone();
    }
    fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    root
}

fn cli(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

/// The output without the timing and the temporary root.
fn text(root: &Path, output: &Output) -> String {
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let root_text = root.canonicalize().unwrap().display().to_string();
    all.replace(&root_text, "ROOT")
        // On Windows the messages keep the root as the shell wrote it.
        .replace(&root.display().to_string(), "ROOT")
        .lines()
        // The heap-profile feature of the all-features test build reports on stderr.
        .filter(|line| !line.starts_with("dhat: "))
        .map(|line| match line.split_once(": ok (") {
            Some((head, _)) => format!("{head}: ok"),
            None => line.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every path under `root` with its bytes; a directory has `None`.
fn tree(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    fn walk(dir: &Path, root: &Path, found: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let relative = path.strip_prefix(root).unwrap().to_path_buf();
            // The heap-profile feature of the all-features test build writes this file.
            if relative == Path::new("dhat-heap.json") {
                continue;
            }
            if path.is_dir() {
                found.insert(relative, None);
                walk(&path, root, found);
            } else {
                found.insert(relative, Some(fs::read(&path).unwrap()));
            }
        }
    }
    let mut found = BTreeMap::new();
    walk(root, root, &mut found);
    found
}

fn assert_dry_run_changes_nothing(root: &Path, args: &[&str]) -> Output {
    let before = tree(root);
    let output = cli(root, args);
    assert_eq!(before, tree(root), "{args:?} changed the project tree");
    output
}

#[test]
fn a_dry_run_writes_no_file_in_a_new_project() {
    for extra in [
        json!({}),
        json!({"lock": true}),
        json!({"optimize": true}),
        json!({"critical": [{"fileToInlinePaths": ["index.html"], "styles": ["display:grid"]}]}),
    ] {
        let root = project(PAGE, extra.clone());
        let output = assert_dry_run_changes_nothing(root.path(), &["build", "--dry-run"]);
        assert!(
            output.status.success(),
            "{extra}: {}",
            text(root.path(), &output)
        );
        assert!(!root.path().join("dist").exists(), "{extra}");
    }
}

#[test]
fn a_dry_run_leaves_published_outputs_and_the_lock_as_they_are() {
    // A stale output, a changed page and a lock manifest stay.
    for extra in [json!({}), json!({"lock": true})] {
        let root = project(PAGE, extra.clone());
        assert!(cli(root.path(), &["build"]).status.success());
        fs::write(
            root.path().join("index.html"),
            PAGE.replace("color:red color:blue", "margin:4px"),
        )
        .unwrap();
        for args in [
            &["build", "--dry-run"][..],
            &["build", "--dry-run", "--optimize"],
        ] {
            let output = assert_dry_run_changes_nothing(root.path(), args);
            assert!(
                output.status.success(),
                "{extra}: {}",
                text(root.path(), &output)
            );
        }
        let css = fs::read_to_string(root.path().join("dist/styles.css")).unwrap();
        assert!(
            css.contains("color:red"),
            "the published CSS is from the first build"
        );
    }
}

#[test]
fn a_dry_run_reports_what_the_build_reports() {
    // The same warnings; `Would write` and one first line are the differences.
    let dry_root = project(PAGE, json!({}));
    let dry = cli(dry_root.path(), &["build", "--dry-run"]);
    let dry_text = text(dry_root.path(), &dry);
    assert!(
        dry_text.contains("- Dry run: no file is written."),
        "{dry_text}"
    );
    assert!(
        dry_text.contains("- Would write dist/styles.css:"),
        "{dry_text}"
    );
    assert!(dry_text.contains("'tablet' is not an area"), "{dry_text}");
    assert!(
        dry_text.contains("'color:red' and 'color:blue' set the same property"),
        "{dry_text}"
    );

    let root = project(PAGE, json!({}));
    let built = cli(root.path(), &["build"]);
    let expected = text(root.path(), &built);
    let as_build = dry_text
        .replace("- Dry run: no file is written.\n", "")
        .replace("Would write", "Wrote");
    assert_eq!(as_build, expected);
    assert_eq!(dry.status.code(), built.status.code());
}

#[test]
fn a_dry_run_fails_as_the_build_fails() {
    let page = PAGE.replace("color:red color:blue", "padding:12");
    let dry_root = project(&page, json!({}));
    let dry = assert_dry_run_changes_nothing(dry_root.path(), &["build", "--dry-run"]);
    let root = project(&page, json!({}));
    let built = cli(root.path(), &["build"]);
    assert!(!dry.status.success());
    assert_eq!(dry.status.code(), built.status.code());
    assert_eq!(text(dry_root.path(), &dry), text(root.path(), &built));
}

#[test]
fn a_dry_run_does_not_create_a_missing_config() {
    let root = tempdir().unwrap();
    fs::write(root.path().join("index.html"), PAGE).unwrap();
    let output = assert_dry_run_changes_nothing(root.path(), &["build", "--dry-run"]);
    assert!(!output.status.success());
    let message = text(root.path(), &output);
    assert!(message.contains("grimoire.config.json"), "{message}");
}

#[test]
fn a_dry_run_is_not_a_watch_option_and_other_options_stay_unknown() {
    let root = project(PAGE, json!({}));
    let output = assert_dry_run_changes_nothing(root.path(), &["build", "--watch", "--dry-run"]);
    assert!(!output.status.success());
    let output = cli(root.path(), &["build", "--dry"]);
    let message = text(root.path(), &output);
    assert!(
        message.contains("build takes --optimize, --dry-run or --watch"),
        "{message}"
    );
}

#[test]
fn the_library_build_takes_the_dry_run_option() {
    let root = project(PAGE, json!({}));
    let before = tree(root.path());
    let options = BuildOptions {
        dry_run: true,
        ..Default::default()
    };
    let summary = build_with(root.path(), &options).unwrap();
    assert_eq!(before, tree(root.path()));
    assert!(summary.dry_run);
    assert_eq!(summary.outputs.len(), 1);
    assert_eq!(summary.spell_warnings.len(), 1);

    let summary = build_with(root.path(), &BuildOptions::default()).unwrap();
    assert!(!summary.dry_run);
    assert!(root.path().join("dist/styles.css").exists());
}
