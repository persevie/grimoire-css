//! End-to-end contracts for draft setup and native ownership on Unix.
#![cfg(unix)]

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const CONFIG: &str = "grimoire/config/grimoire.config.json";
const SCROLLS: &str = "grimoire/config/grimoire.draft.scrolls.json";
const LOCK: &str = "grimoire/draft.lock.json";
const INPUT: &str = "<html class='site'><head><link rel='stylesheet' href='dist/base.css'>\
<link rel='stylesheet' href='dist/styles.css'></head><body></body></html>";

fn cli(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

fn ok(output: Output) {
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn read(root: &Path, path: &str) -> String {
    fs::read_to_string(root.join(path)).unwrap()
}

fn setup(root: &Path) {
    fs::write(root.join("index.html"), INPUT).unwrap();
}

#[test]
fn draft_regenerates_keyframes_and_preserves_normal_build() {
    let root = tempfile::tempdir().unwrap();
    let temporary = tempfile::tempdir().unwrap();
    let root = root.path();
    setup(root);
    fs::create_dir(root.join("dist")).unwrap();
    fs::write(root.join("dist/unrelated.txt"), "preserve").unwrap();

    let input = temporary.path().join("draft.css");
    let original = "/* é @keyframes decoy {} */ .site body{animation:pulse 1s;color:var(--ink)}\n\
                    @keyframes pulse{from{opacity:0}to{opacity:1}}";
    fs::write(&input, original).unwrap();
    let vars = temporary.path().join("vars.json");
    fs::write(
        &vars,
        r#"{".site":{"ink":"red"},"@media print":{".site":{"ink":"black"}}}"#,
    )
    .unwrap();
    let args = [
        "draft",
        input.to_str().unwrap(),
        "--variables",
        vars.to_str().unwrap(),
    ];
    ok(cli(root, &args));
    assert!(root.join(LOCK).is_file());
    assert_eq!(
        read(root, "grimoire/animations/pulse.css"),
        "@keyframes pulse{from{opacity:0}to{opacity:1}}"
    );
    let base = read(root, "dist/base.css");
    assert!(base.contains("@keyframes pulse") && base.contains("@media print"));
    assert_eq!(fs::read_to_string(&input).unwrap(), original);
    ok(cli(root, &["build"]));
    assert_eq!(read(root, "dist/base.css"), base);
    assert_eq!(read(root, "index.html"), INPUT);

    fs::write(&input, original.replace("pulse", "fade")).unwrap();
    fs::remove_file(root.join("dist/base.css")).unwrap();
    ok(cli(root, &["build"]));
    ok(cli(root, &args));
    assert!(read(root, "dist/base.css").contains("@keyframes fade"));
    assert!(!root.join("grimoire/animations/pulse.css").exists());
    assert_eq!(read(root, "dist/unrelated.txt"), "preserve");
}

#[test]
fn draft_reports_published_config_and_project_css() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    setup(root);
    fs::write(
        root.join("draft.css"),
        ".site{color:red}@media print{.site a:hover{color:black}}",
    )
    .unwrap();
    let output = cli(root, &["draft", "draft.css"]);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    ok(output);
    assert!(root.join(CONFIG).is_file());
    assert!(stdout.lines().next().unwrap().contains(CONFIG));
    let bytes = read(root, "dist/styles.css").len();
    assert!(stdout.contains(&format!(
        "Wrote dist/styles.css: 1 scroll activation(s), 0 standalone spell(s), {bytes} CSS bytes; @media print; states hover."
    )));
}

#[test]
fn draft_distinguishes_unchanged_publication_from_same_size_edits() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    setup(root);
    let args = ["draft", "draft.css"];
    let draft = root.join("draft.css");
    fs::write(&draft, ".site{color:red}").unwrap();

    let first = cli(root, &args);
    assert!(String::from_utf8_lossy(&first.stdout).contains("Wrote dist/styles.css:"));
    ok(first);
    let before = read(root, "dist/styles.css");
    let repeat = cli(root, &args);
    let stdout = String::from_utf8_lossy(&repeat.stdout);
    assert!(stdout.contains("Draft outputs unchanged") && stdout.contains(CONFIG));
    assert!(stdout.contains("Unchanged dist/styles.css:"));
    ok(repeat);
    assert_eq!(read(root, "dist/styles.css"), before);

    fs::write(&draft, ".site{color:tan}").unwrap();
    let edit = cli(root, &args);
    assert!(String::from_utf8_lossy(&edit.stdout).contains("Wrote dist/styles.css:"));
    ok(edit);
    let after = read(root, "dist/styles.css");
    assert_eq!(before.len(), after.len());
    assert_ne!(before, after);

    fs::remove_file(root.join("dist/styles.css")).unwrap();
    let restore = cli(root, &args);
    assert!(String::from_utf8_lossy(&restore.stdout).contains("Wrote dist/styles.css:"));
    ok(restore);
    assert_eq!(read(root, "dist/styles.css"), after);
}

#[test]
fn draft_failure_preserves_config_animations_css_and_lock() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    setup(root);
    fs::write(
        root.join("draft.css"),
        ".site body{animation:pulse 1s}\n\
                                      @keyframes pulse{to{opacity:0}}",
    )
    .unwrap();
    ok(cli(root, &["draft", "draft.css"]));
    let paths = [
        CONFIG,
        SCROLLS,
        LOCK,
        "grimoire/animations/pulse.css",
        "dist/base.css",
        "dist/styles.css",
    ];
    let expected = paths.map(|path| read(root, path));
    for css in [
        ".site body{color:blue}@keyframes pulse{to{opacity:0}",
        ".site body{color:blue}@keyframes pulse{to{opacity:0}}@keyframes Pulse{to{opacity:0}}",
        ".site body{color:blue}@media print{@keyframes pulse{to{opacity:0}}}",
        ".site body{background-image:url(relative.svg)}",
        "@media(prefers-color-scheme:dark){.site body{color:white}}@media print{.site body{color:black}}",
    ] {
        fs::write(root.join("draft.css"), css).unwrap();
        let out = cli(root, &["draft", "draft.css"]);
        assert!(!out.status.success(), "{css}");
        assert!(!String::from_utf8_lossy(&out.stdout).contains("Built "));
        assert!(!String::from_utf8_lossy(&out.stdout).contains("Wrote dist/styles.css"));
        assert_eq!(paths.map(|path| read(root, path)), expected, "{css}");
    }
}

#[test]
fn draft_refuses_foreign_outputs_and_edited_owned_config() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    setup(root);
    fs::write(root.join("draft.css"), ".site body{color:red}").unwrap();
    fs::create_dir_all(root.join("grimoire/config")).unwrap();
    fs::write(root.join(CONFIG), "user configuration").unwrap();
    let args = ["draft", "draft.css"];
    assert!(!cli(root, &args).status.success());
    assert_eq!(read(root, CONFIG), "user configuration");
    assert!(!root.join("dist").exists());

    fs::remove_file(root.join(CONFIG)).unwrap();
    fs::create_dir(root.join("dist")).unwrap();
    fs::write(root.join("dist/styles.css"), "user CSS").unwrap();
    assert!(!cli(root, &args).status.success());
    assert_eq!(read(root, "dist/styles.css"), "user CSS");
    assert!(!root.join(CONFIG).exists());

    fs::remove_file(root.join("dist/styles.css")).unwrap();
    ok(cli(root, &args));
    fs::write(root.join(CONFIG), "edited after first build").unwrap();
    assert!(!cli(root, &args).status.success());
    assert_eq!(read(root, CONFIG), "edited after first build");
}

#[test]
fn draft_owns_only_files_under_its_project() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let root = root.path();
    setup(root);
    fs::write(root.join("draft.css"), ".site body{color:red}").unwrap();
    symlink(outside.path(), root.join("grimoire")).unwrap();
    assert!(!cli(root, &["draft", "draft.css"]).status.success());
    assert!(fs::read_dir(outside.path()).unwrap().next().is_none());
    assert!(!root.join("dist").exists());
}

#[test]
fn draft_explains_empty_project_output() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let page = "<html><head></head><body></body></html>";
    fs::write(root.join("index.html"), page).unwrap();
    fs::write(root.join("draft.css"), ".application body{color:red}").unwrap();
    let args = ["draft", "draft.css"];

    let first = cli(root, &args);
    let stdout = String::from_utf8_lossy(&first.stdout);
    let status = stdout.lines().next().unwrap();
    assert!(status.starts_with(
        r#"Draft published. No styles were emitted to dist/styles.css. Check for the class "application" in the HTML"#
    ), "{stdout}");
    assert!(status.contains("then run grimoire_css build.") && status.contains(CONFIG));
    assert!(stdout.contains("Wrote dist/styles.css: 0 spells."));
    assert!(stdout.contains("index.html does not link dist/base.css"));
    assert!(stdout.contains("index.html does not link dist/styles.css"));
    ok(first);
    assert_eq!(read(root, "index.html"), page);
    assert!(read(root, "dist/styles.css").is_empty());

    let repeat = cli(root, &args);
    let stdout = String::from_utf8_lossy(&repeat.stdout);
    assert!(
        stdout.starts_with("Draft outputs unchanged. No styles were emitted to dist/styles.css.")
    );
    assert!(stdout.contains("Unchanged dist/styles.css: 0 spells."));
    ok(repeat);

    fs::write(
        root.join("index.html"),
        INPUT.replace("'site'", "'application'"),
    )
    .unwrap();
    ok(cli(root, &["build"]));
    assert!(read(root, "dist/styles.css").contains(".application body{color:red;}"));
    let rebuilt_draft = cli(root, &args);
    assert!(!String::from_utf8_lossy(&rebuilt_draft.stdout).contains("No styles were emitted"));
    ok(rebuilt_draft);
}

#[test]
fn draft_parse_error_reports_source_location_and_preserves_publication() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    setup(root);
    fs::create_dir(root.join("styles")).unwrap();
    let path = "styles/draft.css";
    let args = ["draft", path];
    let original =
        ".site { color: black; }\n@media screen and (max-width: 767px) { .site { color: red; } }\n";
    fs::write(root.join(path), original).unwrap();
    ok(cli(root, &args));
    let published = [CONFIG, SCROLLS, LOCK, "dist/base.css", "dist/styles.css"];
    let before = published.map(|file| fs::read(root.join(file)).unwrap());

    let invalid =
        ".site { color: blue; }\n@media (max-width: 767px) and screen { .site { color: red; } }\n";
    fs::write(root.join(path), invalid).unwrap();
    let output = cli(root, &args);
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(
        error.contains("Malformed CSS") && error.contains("styles/draft.css:2:30"),
        "{error}"
    );
    assert!(
        error.contains(r#"Unexpected token Ident("screen")"#),
        "{error}"
    );
    assert_eq!(
        published.map(|file| fs::read(root.join(file)).unwrap()),
        before
    );
    assert_eq!(read(root, path), invalid);

    fs::write(root.join(path), original.replace("black", "blue")).unwrap();
    ok(cli(root, &args));
    let compiled = read(root, "dist/styles.css");
    assert!(
        compiled.contains(".site{color:blue;}")
            && compiled.contains("@media screen and (max-width: 767px)")
    );
}

#[test]
fn draft_cascade_error_explains_local_media_repairs() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    setup(root);
    let args = ["draft", "draft.css"];
    let path = root.join("draft.css");

    for (css, expected) in [
        (
            "@media (max-width:767px){.site body{color:red}} .site body{color:blue}",
            "Move the base rule before the media block if the media declaration should win.",
        ),
        (
            "@media (max-width:767px){.site body{color:red}} @media (max-width:767px){.site body{color:blue}}",
            "These rules use separate blocks for the same media query.",
        ),
    ] {
        fs::write(&path, css).unwrap();
        let output = cli(root, &args);
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(
            error.contains("CSS cascade conflict") && error.contains(expected),
            "{error}"
        );
        assert_eq!(read(root, "draft.css"), css);
        assert!(!root.join(CONFIG).exists());
        assert!(!root.join("dist").exists());
    }

    fs::write(&path, ".site body{color:red}.app body{color:blue}").unwrap();
    let output = cli(root, &args);
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(error.contains("CSS cascade conflict") && error.contains("shared.styles"));
    assert!(!error.contains("Grimoire emits base rules") && !error.contains("separate blocks"));
    assert!(!root.join(CONFIG).exists());

    fs::write(
        &path,
        "@media (max-width:767px){.site body{color:red}} .site.site body{color:blue}",
    )
    .unwrap();
    ok(cli(root, &args));
    let compiled = read(root, "dist/styles.css");
    assert!(compiled.contains(".site.site body{color:blue;}"));
    assert!(compiled.contains(".site body{color:red;}"));

    fs::write(
        &path,
        ".site body{color:red} @media (max-width:767px){.site body{color:blue}}",
    )
    .unwrap();
    ok(cli(root, &args));
    let compiled = read(root, "dist/styles.css");
    assert!(compiled.find("color:red;").unwrap() < compiled.find("color:blue;").unwrap());
}

#[test]
fn draft_suggests_repairs_for_overlapping_viewport_rules() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    setup(root);
    let args = ["draft", "draft.css"];
    let path = root.join("draft.css");
    let base = "@media (max-width:760px){.site body{font-size:clamp(16px,calc(8px + 2vw),32px)}}";
    let redundant = format!("{base}\n@media (max-width:400px){{.site body{{font-size:16px}}}}");
    fs::write(&path, base).unwrap();
    ok(cli(root, &args));
    let published = [CONFIG, SCROLLS, LOCK, "dist/base.css", "dist/styles.css"];
    let before = published.map(|file| fs::read(root.join(file)).unwrap());

    fs::write(&path, &redundant).unwrap();
    let output = cli(root, &args);
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    for phrase in [
        "These viewport-width queries can overlap.",
        "same value everywhere it applies",
        "repeat the leading class",
        "No partial migration",
    ] {
        assert!(error.contains(phrase), "{error}");
    }
    assert_eq!(read(root, "draft.css"), redundant);
    assert_eq!(
        published.map(|file| fs::read(root.join(file)).unwrap()),
        before
    );

    let shorthand = "@media (max-width:760px){.site body{margin:0}} @media (max-width:400px){.site body{margin-left:20px}}";
    fs::write(&path, shorthand).unwrap();
    let output = cli(root, &args);
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(
        error.contains("CSS cascade conflict") && !error.contains("repeat the leading class"),
        "{error}"
    );

    fs::write(
        &path,
        format!("{base}\n@media (max-width:400px){{.site.site body{{font-size:18px}}}}"),
    )
    .unwrap();
    ok(cli(root, &args));
    let compiled = read(root, "dist/styles.css");
    assert!(
        compiled.contains(".site.site body{font-size:18px;}"),
        "{compiled}"
    );
}

#[test]
fn draft_reports_only_missing_stylesheet_links_by_page() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    setup(root);
    let no_project = INPUT.replace("<link rel='stylesheet' href='dist/styles.css'>", "");
    let no_shared = INPUT.replace("<link rel='stylesheet' href='dist/base.css'>", "");
    fs::write(root.join("article.html"), &no_project).unwrap();
    fs::write(root.join("notes.html"), &no_shared).unwrap();
    fs::write(root.join("draft.css"), ".site body{color:red}").unwrap();
    let args = ["draft", "draft.css"];

    let first = cli(root, &args);
    let stdout = String::from_utf8_lossy(&first.stdout).into_owned();
    ok(first);
    let warnings: Vec<_> = stdout
        .lines()
        .filter(|line| line.contains("does not link"))
        .collect();
    assert_eq!(
        warnings,
        [
            "Warning: article.html does not link dist/styles.css. Add <link rel=\"stylesheet\" href=\"dist/styles.css\"> to its <head>.",
            "Warning: notes.html does not link dist/base.css. Add <link rel=\"stylesheet\" href=\"dist/base.css\"> to its <head>.",
        ],
        "{stdout}"
    );
    assert_eq!(read(root, "index.html"), INPUT);
    assert_eq!(read(root, "article.html"), no_project);
    assert_eq!(read(root, "notes.html"), no_shared);

    for page in ["article.html", "notes.html"] {
        fs::write(root.join(page), INPUT).unwrap();
    }
    let linked = cli(root, &args);
    assert!(!String::from_utf8_lossy(&linked.stdout).contains("does not link"));
    ok(linked);
}
