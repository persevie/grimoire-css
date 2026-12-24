use grimoire_css_lib::{GrimoireCssError, build};
use serde_json::json;
use std::{
    fs,
    path::Path,
    time::{Duration, SystemTime},
};

fn fixture(html: &str, raw: &str) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
    fs::create_dir(root.path().join("dist")).unwrap();
    fs::write(root.path().join("input.html"), "\"color:red\"").unwrap();
    fs::write(root.path().join("page.html"), html).unwrap();
    fs::write(root.path().join("raw.css"), raw).unwrap();
    fs::write(root.path().join(".browserslistrc"), "defaults").unwrap();
    fs::write(root.path().join("grimoire/config/grimoire.config.json"), serde_json::to_vec(&json!({
        "optimize": true,
        "scrolls":[{"name":"card","spells":["color:blue"]}],
        "projects":[{"projectName":"main","inputPaths":["input.html"],"output":"dist/main.css"}],
        "shared":[{"output":"dist/shared.css","styles":["raw.css"]}],
        "critical":[{"fileToInlinePaths":["page.html"],"styles":["raw.css"]}],
        "lock":true
    })).unwrap()).unwrap();
    fs::write(root.path().join("dist/main.css"), "project-sentinel").unwrap();
    fs::write(root.path().join("dist/shared.css"), "shared-sentinel").unwrap();
    root
}

fn unchanged(root: &Path, html: &str, config: &[u8]) {
    assert_eq!(
        fs::read_to_string(root.join("dist/main.css")).unwrap(),
        "project-sentinel"
    );
    assert_eq!(
        fs::read_to_string(root.join("dist/shared.css")).unwrap(),
        "shared-sentinel"
    );
    assert_eq!(fs::read_to_string(root.join("page.html")).unwrap(), html);
    assert_eq!(
        fs::read(root.join("grimoire/config/grimoire.config.json")).unwrap(),
        config
    );
    assert!(!root.join("grimoire/grimoire.lock.json").exists());
}

#[test]
fn late_shared_generation_failure_preserves_project_html_and_lock() {
    let html = "<head></head><p class='color:red'>";
    let root = fixture(html, "body{color:rgb(}");
    let config = fs::read(root.path().join("grimoire/config/grimoire.config.json")).unwrap();
    assert!(build(root.path()).is_err());
    unchanged(root.path(), html, &config);
}

#[test]
fn full_prepared_html_feedback_rejects_new_and_removed_tokens_before_all_writes() {
    // A closing tag in a CSS string still closes the HTML raw-text element.
    for (html, raw) in [
        (
            "<head></head><p class='color:red'>",
            r#"body:before{content:"</STYLE><!-- 'card' --><style>"}"#,
        ),
        (
            "<head><style data-grimoire-critical-css></STYLE><!-- 'card' --><style></style></head><p class='color:red'>",
            "body{color:red}",
        ),
    ] {
        let root = fixture(html, raw);
        let config = fs::read(root.path().join("grimoire/config/grimoire.config.json")).unwrap();
        assert!(matches!(
            build(root.path()),
            Err(GrimoireCssError::OutputFeedback { .. })
        ));
        unchanged(root.path(), html, &config);
    }
}

#[test]
fn reordered_existing_critical_tokens_fail_before_all_writes() {
    let css = r#"body:before{content:"</STYLE><!-- 'card' --><style>"}"#;
    let ordered = format!(
        "<head><!-- 'color:blue' --><style data-grimoire-critical-css>{css}</style></head>"
    );
    let control = fixture(&ordered, css);
    build(control.path()).unwrap();

    let html = format!(
        "<head><style data-grimoire-critical-css>{css}</style><!-- 'color:blue' --></head>"
    );
    let root = fixture(&html, css);
    let config = fs::read(root.path().join("grimoire/config/grimoire.config.json")).unwrap();
    let result = build(root.path());
    assert!(
        matches!(result, Err(GrimoireCssError::OutputFeedback { .. })),
        "reordering the same token set must fail: {result:?}"
    );
    unchanged(root.path(), &html, &config);
}

#[test]
fn source_comments_count_in_feedback_and_unchanged_critical_bytes_are_not_written() {
    let root = fixture(
        "<head></head><!-- 'card' --><p class='color:red'>",
        "body:before{content:\"card\"}",
    );
    build(root.path()).unwrap();
    let path = root.path().join("page.html");
    let first = fs::read(&path).unwrap();
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(946684800);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(old))
        .unwrap();
    build(root.path()).unwrap();
    assert_eq!(fs::read(&path).unwrap(), first);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), old);
}

#[test]
fn all_old_blocks_are_replaced_by_one_block_with_head_or_eof_insertion() {
    for (html, expected) in [
        (
            "<head><style data-grimoire-critical-css>body{color:blue}</style><style data-grimoire-critical-css>body{color:red}</style></head>",
            "<head><style data-grimoire-critical-css>body{color:red}</style></head>",
        ),
        (
            "<p>🧙</p>",
            "<p>🧙</p><style data-grimoire-critical-css>body{color:red}</style>",
        ),
    ] {
        let root = fixture(html, "body{color:red}");
        build(root.path()).unwrap();
        assert_eq!(
            fs::read_to_string(root.path().join("page.html")).unwrap(),
            expected
        );
    }
}

#[test]
fn default_prepared_output_limit_rejects_html_growth_before_publication() {
    let mut html = String::from("<head></head>");
    html.extend(std::iter::repeat_n(' ', 64 * 1024 * 1024 - html.len()));
    let root = fixture(&html, "body{color:red}");
    let config = fs::read(root.path().join("grimoire/config/grimoire.config.json")).unwrap();
    assert!(matches!(
        build(root.path()),
        Err(GrimoireCssError::ResourceLimit {
            resource: "prepared output bytes",
            limit: 67108864,
            ..
        })
    ));
    unchanged(root.path(), &html, &config);
}

#[test]
fn real_cli_rejects_missing_or_invalid_required_raw_style_before_all_writes() {
    for mode in ["missing", "directory", "utf8"] {
        let html = "<head></head><p class='color:red'>";
        let root = fixture(html, "body{color:red}");
        let raw = root.path().join("raw.css");
        match mode {
            "missing" => fs::remove_file(&raw).unwrap(),
            "directory" => {
                fs::remove_file(&raw).unwrap();
                fs::create_dir(&raw).unwrap();
            }
            "utf8" => fs::write(&raw, [0xff]).unwrap(),
            _ => unreachable!(),
        }
        let config = fs::read(root.path().join("grimoire/config/grimoire.config.json")).unwrap();
        let result = std::process::Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
            .arg("build")
            .current_dir(root.path())
            .output()
            .unwrap();
        assert!(
            !result.status.success(),
            "{mode}: unexpectedly accepted required raw style"
        );
        unchanged(root.path(), html, &config);
    }
}

#[test]
fn inactive_shared_and_unmatched_critical_styles_do_not_invalidate_a_stable_build() {
    let html = "<head></head>";
    let root = fixture(html, "body{color:red}");
    let config_path = root.path().join("grimoire/config/grimoire.config.json");
    let mut config: serde_json::Value =
        serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
    config["shared"][0]["output"] = json!("");
    config["critical"][0]["fileToInlinePaths"] = json!(["missing/*.html"]);
    fs::write(config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    build(root.path()).unwrap();
    assert_eq!(
        fs::read_to_string(root.path().join("dist/main.css")).unwrap(),
        ".color\\:red{color:red}"
    );
    assert_eq!(
        fs::read_to_string(root.path().join("dist/shared.css")).unwrap(),
        "shared-sentinel"
    );
    assert_eq!(
        fs::read_to_string(root.path().join("page.html")).unwrap(),
        html
    );
}
