use grimoire_css_lib::{
    BuildSession, Cancellation, Change, ChangeSet, SessionOptions, build_in_memory,
    config::{ConfigInMemory, ConfigInMemoryEntry},
};
use serde_json::json;
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

const PAGE: &str = r#"<p class="padding-left:24px padding:8px color:red color:blue"></p>"#;
const PADDING: &str = r".padding\:8px{padding:8px";
const LEFT: &str = r".padding-left\:24px{padding-left:24px";

fn fixture(root: &Path, paths: &[&str]) {
    let config = root.join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(
        config,
        json!({
            "projects": [{"inputPaths": paths, "output": "dist/styles.css"}],
            "scrolls": [{"name": "card", "spells": ["padding-left:3px", "padding:2px", "print__color:red", "print__color:blue"]}],
            "shared": [{"output": "dist/shared.css", "styles": ["margin-left:24px", "margin:8px"]}]
        })
        .to_string(),
    )
    .unwrap();
}

fn cli(root: &Path, optimize: bool) -> String {
    let mut command = Command::new(env!("CARGO_BIN_EXE_grimoire_css"));
    command.current_dir(root).arg("build");
    if optimize {
        command.arg("--optimize");
    }
    let output = command.output().unwrap();
    assert!(output.status.success(), "{output:?}");
    fs::read_to_string(root.join("dist/styles.css")).unwrap()
}

fn before(css: &str, first: &str, second: &str) {
    assert!(
        css.find(first).unwrap_or_else(|| panic!("{first}: {css}"))
            < css
                .find(second)
                .unwrap_or_else(|| panic!("{second}: {css}")),
        "{css}"
    );
}

#[test]
fn duplicate_discovery_and_input_order_do_not_set_project_precedence() {
    let root = tempdir().unwrap();
    let root = root.path();
    fs::write(root.join("page.html"), PAGE).unwrap();
    for optimize in [false, true] {
        fixture(root, &["before.txt", "page.html"]);
        fs::write(root.join("before.txt"), "// example").unwrap();
        let expected = cli(root, optimize);
        fs::write(root.join("before.txt"), "// padding-left:24px color:red").unwrap();
        assert_eq!(cli(root, optimize), expected);
        fixture(root, &["page.html", "before.txt"]);
        assert_eq!(cli(root, optimize), expected);
        before(&expected, PADDING, LEFT);
        before(&expected, r".color\:blue{", r".color\:red{");
        let shared = fs::read_to_string(root.join("dist/shared.css")).unwrap();
        before(&shared, r".margin-left\:24px{", r".margin\:8px{");
    }
}

#[test]
fn shorthands_scrolls_and_media_have_explicit_precedence() {
    let root = tempdir().unwrap();
    let root = root.path();
    fixture(root, &["page.html"]);
    fs::write(
        root.join("page.html"),
        r#"<p class="print__padding-left:24px print__padding:8px md__padding-left:24px md__padding:8px border-left-width:4px border-width:2px border:1px_solid_red padding-left:24px card"></p>"#,
    )
    .unwrap();
    let css = cli(root, false);
    before(&css, r".card{padding-left:3px;}", r".card{padding:2px;}");
    before(&css, r".card{padding:2px;}", LEFT);
    before(&css, r".border\:", r".border-width\:");
    before(&css, r".border-width\:", r".border-left-width\:");
    before(&css, r".md\_\_padding\:", r".md\_\_padding-left\:");
    before(&css, r".print\_\_padding\:", r".print\_\_padding-left\:");
    before(&css, r".md\_\_padding-left\:", r".print\_\_padding\:");
    before(
        &css,
        "@media print{.card{color:red;}}",
        "@media print{.card{color:blue;}}",
    );
}

#[test]
fn project_orders_width_ranges_without_rounding() {
    let root = tempdir().unwrap();
    let root = root.path();
    fixture(root, &["page.html"]);
    fs::write(
        root.join("page.html"),
        r#"<p class="md__color:red (640px<=width<1024px)__color:blue (width>768.2px)__color:green (width>=768.1px)__color:purple (1024px>width>=900px)__color:black (width<1200px)__color:yellow"></p>"#,
    )
    .unwrap();
    let css = cli(root, false);
    let queries = [
        "@media (640px<=width<1024px)",
        "@media (min-width: 768px)",
        "@media (width>=768.1px)",
        "@media (width>768.2px)",
        "@media (1024px>width>=900px)",
        "@media (width<1200px)",
    ];
    for pair in queries.windows(2) {
        before(&css, pair[0], pair[1]);
    }
}

#[test]
fn warm_memory_and_disk_builds_keep_bytes_after_ambient_duplicates() {
    let config = ConfigInMemory {
        css_tokens: Default::default(),
        tokens: Default::default(),
        names: Default::default(),
        projects: vec![ConfigInMemoryEntry {
            name: "main".into(),
            content: vec!["// example".into(), PAGE.into()],
        }],
        variables: None,
        scrolls: None,
        custom_animations: Default::default(),
        browserslist_content: None,
    };
    let expected = build_in_memory(&config).unwrap().remove(0).content;
    before(&expected, PADDING, LEFT);
    let cancel = Cancellation::default();
    let mut memory = BuildSession::open_in_memory(config, SessionOptions::default()).unwrap();
    assert_eq!(
        memory.build(&cancel).unwrap().compiled_outputs[0]
            .content
            .as_str(),
        expected
    );
    let changed = memory
        .apply(
            ChangeSet {
                changes: vec![Change::DocumentChanged {
                    uri: "memory:0/0".into(),
                    version: 1,
                    text: "// padding-left:24px".into(),
                }],
            },
            &cancel,
        )
        .unwrap();
    assert_eq!(changed.compiled_outputs[0].content.as_str(), expected);

    let root = tempdir().unwrap();
    let root = root.path();
    fixture(root, &["before.txt", "page.html"]);
    let before_file = root.join("before.txt");
    fs::write(&before_file, "// example").unwrap();
    fs::write(root.join("page.html"), PAGE).unwrap();
    let mut disk = BuildSession::open(root, SessionOptions::default()).unwrap();
    disk.build(&cancel).unwrap();
    let output = root.join("dist/styles.css");
    let expected = fs::read(&output).unwrap();
    fs::write(&before_file, "// padding-left:24px").unwrap();
    disk.apply(
        ChangeSet {
            changes: vec![Change::PathChanged(before_file)],
        },
        &cancel,
    )
    .unwrap();
    assert_eq!(fs::read(output).unwrap(), expected);
}
