//! A value that the CSS parser of the build does not read gives the warning
//! `invalid_value` in `build` and `lint`.

use grimoire_css_lib::{BuildOptions, build_with};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, path::Path, process::Command};
use tempfile::{TempDir, tempdir};

fn project(classes: &[&str], extra: Value) -> TempDir {
    let root = tempdir().unwrap();
    let config_path = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    let body = classes
        .iter()
        .map(|class| format!("<p class=\"{class}\">x</p>\n"))
        .collect::<String>();
    fs::write(
        root.path().join("index.html"),
        format!(
            "<!doctype html><html><head><link rel=\"stylesheet\" href=\"dist/styles.css\"></head><body>\n{body}</body></html>\n"
        ),
    )
    .unwrap();
    let mut config = json!({
        "projects": [{"inputPaths": ["index.html"], "output": "dist/styles.css"}]
    });
    for (key, value) in extra.as_object().unwrap() {
        config[key] = value.clone();
    }
    fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    root
}

/// Code, message and token of each warning of a real build.
fn build_warnings(root: &Path) -> BTreeSet<(String, String, String)> {
    build_with(root, &BuildOptions::default())
        .unwrap()
        .spell_warnings
        .iter()
        .map(|warning| {
            (
                warning.code.to_string(),
                warning.message.clone(),
                warning.token.clone(),
            )
        })
        .collect()
}

/// Code, message and token of each warning of `lint`; `lint` must report no error.
#[cfg(feature = "analyzer")]
fn lint_warnings(root: &Path) -> BTreeSet<(String, String, String)> {
    let output = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root)
        .arg("lint")
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
    assert_eq!(report["errors"], json!([]), "{report}");
    report["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["code"].as_str().unwrap().to_string(),
                item["message"].as_str().unwrap().to_string(),
                item["occurrence"]["token"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn invalid(
    pair: &str,
    property: &str,
    hint: Option<&str>,
    token: &str,
) -> (String, String, String) {
    let hint = hint.map_or(String::new(), |fixed| format!(" Did you mean {fixed}?"));
    (
        "invalid_value".to_string(),
        format!("The value of '{pair}' is not valid for {property}, so browsers ignore it.{hint}"),
        token.to_string(),
    )
}

#[test]
fn an_invalid_value_gives_one_warning_in_build_and_lint_and_the_css_stays() {
    let root = project(
        &[
            "display:flx",
            "color:notacolor",
            "md__{:hover}width:10pxx",
            "border:1px_solid_redd",
        ],
        json!({}),
    );
    let expected = BTreeSet::from([
        invalid(
            "display:flx",
            "display",
            Some("display:flex"),
            "display:flx",
        ),
        invalid("color:notacolor", "color", None, "color:notacolor"),
        invalid(
            "width:10pxx",
            "width",
            Some("width:10px"),
            "md__{:hover}width:10pxx",
        ),
        invalid(
            "border:1px_solid_redd",
            "border",
            Some("border:1px_solid_red"),
            "border:1px_solid_redd",
        ),
    ]);
    assert_eq!(build_warnings(root.path()), expected);
    #[cfg(feature = "analyzer")]
    assert_eq!(lint_warnings(root.path()), expected);
    let css = fs::read_to_string(root.path().join("dist/styles.css")).unwrap();
    for declaration in [
        "display:flx;",
        "color:notacolor;",
        "width:10pxx;",
        "border:1px solid redd;",
    ] {
        assert!(css.contains(declaration), "{declaration}: {css}");
    }
}

#[test]
fn the_cli_build_prints_the_warning_and_succeeds() {
    // The exit code and the stylesheet do not change.
    let root = project(&["display:flx"], json!({}));
    for arguments in [
        &["build"][..],
        &["build", "--dry-run"],
        &["build", "--optimize"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
            .current_dir(root.path())
            .args(arguments)
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{arguments:?}: {text}");
        assert!(
            text.contains("The value of 'display:flx' is not valid for display")
                && text.contains("Did you mean display:flex?"),
            "{arguments:?}: {text}"
        );
    }
}

#[test]
fn valid_and_unchecked_values_give_no_warning() {
    let root = project(
        &[
            "display:flex",
            "color:#1d4ed8",
            "margin:0_auto",
            "border:1px_solid_red_!important",
            "box-shadow:none",
            "transform-style:preserve-3d",
            "image-rendering:pixelated",
            "white-space:wrap",
            "color-scheme:light_dark",
            "width:calc(10px_+_5pxx)",
            "color:var(--brand)",
            "color:g-rgba(#fff_0.5)",
            "font-size:mfs(16px_24px)",
            "--tone:flx",
            "-webkit-line-clamp:three",
            "display:inherit",
            "animation:pulse_1s_infinite",
            "my-prop:flx",
        ],
        json!({"properties": ["my-prop"]}),
    );
    assert_eq!(build_warnings(root.path()), BTreeSet::new());
    #[cfg(feature = "analyzer")]
    assert_eq!(lint_warnings(root.path()), BTreeSet::new());
}

#[test]
fn a_group_and_a_scroll_are_checked_by_their_leaves() {
    // One warning for a token, about its first invalid property and value.
    let root = project(
        &[
            "color:red;display:flx;width:10pxx",
            "card",
            "box:blok",
            "tablet__gap:4px",
        ],
        json!({
            "scrolls": [
                {"name": "card", "spells": ["padding:8px", "position:stiky"]},
                {"name": "box", "spells": ["display:$"]}
            ]
        }),
    );
    let expected = BTreeSet::from([
        invalid(
            "display:flx",
            "display",
            Some("display:flex"),
            "color:red;display:flx;width:10pxx",
        ),
        invalid(
            "position:stiky",
            "position",
            Some("position:sticky"),
            "card",
        ),
        invalid("display:blok", "display", Some("display:block"), "box:blok"),
    ]);
    let other_code = |found: BTreeSet<(String, String, String)>| {
        found
            .into_iter()
            .filter(|(code, _, _)| code == "invalid_value")
            .collect::<BTreeSet<_>>()
    };
    let from_build = build_warnings(root.path());
    assert!(
        from_build
            .iter()
            .any(|(code, _, token)| code == "not_an_area" && token == "tablet__gap:4px"),
        "{from_build:?}"
    );
    assert_eq!(other_code(from_build), expected);
    #[cfg(feature = "analyzer")]
    assert_eq!(other_code(lint_warnings(root.path())), expected);
}

#[test]
fn a_variable_is_checked_by_its_value_in_build_and_lint() {
    let root = project(
        &["width:$wide", "height:$tall", "margin:$(gap)_auto"],
        json!({"variables": {"wide": "10pxx", "tall": "4rem", "gap": "8px"}}),
    );
    let expected = BTreeSet::from([invalid(
        "width:10pxx",
        "width",
        Some("width:10px"),
        "width:$wide",
    )]);
    assert_eq!(build_warnings(root.path()), expected);
    #[cfg(feature = "analyzer")]
    assert_eq!(lint_warnings(root.path()), expected);
}
