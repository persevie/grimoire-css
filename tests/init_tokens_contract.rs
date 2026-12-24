//! `init --tokens` writes a starting scale to `grimoire/tokens.css`, lists it in the
//! shared styles and turns on the token mode.

use serde_json::{Value, json};
use std::{fs, path::Path, process::Command, process::Output};
use tempfile::{TempDir, tempdir};

fn cli(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn page(root: &Path, classes: &str) {
    fs::write(
        root.join("index.html"),
        format!(
            "<!doctype html><html><head><link rel=\"stylesheet\" href=\"dist/base.css\"><link rel=\"stylesheet\" href=\"dist/styles.css\"></head><body><p class=\"{classes}\">x</p></body></html>\n"
        ),
    )
    .unwrap();
}

fn initialized(args: &[&str]) -> (TempDir, String) {
    let root = tempdir().unwrap();
    page(root.path(), "padding:$space-2");
    let output = cli(root.path(), args);
    assert!(output.status.success(), "{}", text(&output));
    let shown = text(&output);
    (root, shown)
}

fn config(root: &Path) -> Value {
    serde_json::from_slice(&fs::read(root.join("grimoire/config/grimoire.config.json")).unwrap())
        .unwrap()
}

#[test]
fn init_with_tokens_writes_the_scale_and_the_config_uses_it() {
    let (root, shown) = initialized(&["init", "--auto", "--tokens"]);
    assert!(
        shown.contains("Created grimoire/tokens.css: the scale of spacing, text sizes and radii."),
        "{shown}"
    );
    let scale = fs::read_to_string(root.path().join("grimoire/tokens.css")).unwrap();
    for declaration in [
        "--space-1: 4px;",
        "--space-2: 8px;",
        "--space-3: 12px;",
        "--space-4: 16px;",
        "--space-5: 24px;",
        "--space-6: 32px;",
        "--space-7: 48px;",
        "--space-8: 64px;",
        "--text-sm: 14px;",
        "--text-base: 16px;",
        "--text-lg: 18px;",
        "--text-xl: 20px;",
        "--text-2xl: 24px;",
        "--radius-sm: 4px;",
        "--radius-md: 8px;",
        "--radius-lg: 12px;",
    ] {
        assert!(scale.contains(declaration), "{declaration}: {scale}");
    }
    // The scale has no colors: a project sets them with its themes.
    let rules = scale.split("*/").nth(1).unwrap();
    assert!(!rules.contains('#') && !rules.contains("color"), "{rules}");

    let config = config(root.path());
    assert_eq!(config["tokens"], json!("warn"));
    assert_eq!(
        config["shared"][0]["styles"],
        json!(["grimoire/tokens.css"])
    );
    assert_eq!(config["shared"][0]["reset"], json!(true));
    assert!(config.get("variables").is_none(), "{config}");

    let handbook = fs::read_to_string(root.path().join("grimoire/AGENTS.md")).unwrap();
    assert!(
        handbook.contains(
            "Take colors, spacing, text sizes and radii from the tokens in grimoire/tokens.css"
        ),
        "the handbook lacks the tokens section"
    );
}

#[test]
fn the_new_project_builds_with_the_tokens_and_the_mode_warns_about_a_literal() {
    let (root, _) = initialized(&["init", "--auto", "--tokens"]);
    page(
        root.path(),
        "padding:$space-2 font-size:$text-lg border-radius:$radius-md gap:$(space-4) margin:calc($space-2_*_2)",
    );
    let output = cli(root.path(), &["build"]);
    let shown = text(&output);
    assert!(output.status.success(), "{shown}");
    assert!(!shown.contains("warning"), "{shown}");
    let css = fs::read_to_string(root.path().join("dist/styles.css")).unwrap();
    for declaration in [
        "padding:var(--space-2);",
        "font-size:var(--text-lg);",
        "border-radius:var(--radius-md);",
        "gap:var(--space-4);",
        "margin:calc(var(--space-2) * 2);",
    ] {
        assert!(css.contains(declaration), "{declaration}: {css}");
    }
    let base = fs::read_to_string(root.path().join("dist/base.css")).unwrap();
    assert!(base.contains("--space-2: 8px;"), "{base}");

    page(root.path(), "padding:8px");
    let shown = text(&cli(root.path(), &["build"]));
    assert!(
        shown.contains(
            "Length 8px in 'padding:8px' is not a token. Use one of $radius-md, $space-2."
        ),
        "{shown}"
    );

    #[cfg(feature = "analyzer")]
    {
        let vars: Value =
            serde_json::from_slice(&cli(root.path(), &["list", "vars"]).stdout).unwrap();
        assert_eq!(vars["vars"].as_array().unwrap().len(), 16, "{vars}");
    }

    let schema: Value =
        serde_json::from_str(include_str!("../src/core/config/config-schema.json")).unwrap();
    let written = config(root.path());
    for key in written.as_object().unwrap().keys() {
        assert!(
            schema["properties"].get(key).is_some(),
            "{key} is not in the schema"
        );
    }
}

#[test]
fn init_without_tokens_writes_the_same_config_as_before() {
    let (plain, shown) = initialized(&["init", "--auto"]);
    assert!(!plain.path().join("grimoire/tokens.css").exists());
    assert!(!shown.contains("tokens"), "{shown}");
    let config = config(plain.path());
    assert!(config.get("tokens").is_none(), "{config}");
    assert!(config["shared"][0].get("styles").is_none(), "{config}");
    let handbook = fs::read_to_string(plain.path().join("grimoire/AGENTS.md")).unwrap();
    assert!(!handbook.contains("Tokens of this project"));

    // The two configs differ only by the two keys of the tokens.
    let (with_tokens, _) = initialized(&["init", "--auto", "--tokens"]);
    let mut other = self::config(with_tokens.path());
    other.as_object_mut().unwrap().remove("tokens");
    other["shared"][0].as_object_mut().unwrap().remove("styles");
    assert_eq!(other, config);
}

#[test]
fn init_with_tokens_keeps_existing_files() {
    let root = tempdir().unwrap();
    page(root.path(), "color:red");
    fs::create_dir_all(root.path().join("grimoire")).unwrap();
    fs::write(root.path().join("grimoire/tokens.css"), ":root{--mine:1px}").unwrap();
    let output = cli(root.path(), &["init", "--tokens"]);
    let shown = text(&output);
    assert!(output.status.success(), "{shown}");
    assert!(
        shown.contains("grimoire/tokens.css is present and is not changed."),
        "{shown}"
    );
    assert_eq!(
        fs::read_to_string(root.path().join("grimoire/tokens.css")).unwrap(),
        ":root{--mine:1px}"
    );
    assert_eq!(config(root.path())["tokens"], json!("warn"));

    // A second run does not rewrite the config.
    let before = fs::read(root.path().join("grimoire/config/grimoire.config.json")).unwrap();
    let plain = tempdir().unwrap();
    page(plain.path(), "color:red");
    assert!(cli(plain.path(), &["init"]).status.success());
    let plain_config = fs::read(plain.path().join("grimoire/config/grimoire.config.json")).unwrap();
    let again = cli(plain.path(), &["init", "--tokens"]);
    let shown = text(&again);
    assert!(again.status.success(), "{shown}");
    assert!(
        shown.contains("--tokens applies to a new config, so nothing is changed."),
        "{shown}"
    );
    assert_eq!(
        fs::read(plain.path().join("grimoire/config/grimoire.config.json")).unwrap(),
        plain_config
    );
    assert!(!plain.path().join("grimoire/tokens.css").exists());
    assert_eq!(
        fs::read(root.path().join("grimoire/config/grimoire.config.json")).unwrap(),
        before
    );
}

#[test]
fn help_and_the_guide_name_the_option() {
    let root = tempdir().unwrap();
    let help = text(&cli(root.path(), &["init", "--help"]));
    assert!(
        help.contains("Usage: grimoire_css init [--auto] [--tokens]"),
        "{help}"
    );
    let guide = text(&cli(root.path(), &["guide", "commands"]));
    assert!(
        guide.contains("--tokens adds grimoire/tokens.css"),
        "{guide}"
    );
    let unknown = cli(root.path(), &["init", "--token"]);
    assert!(!unknown.status.success());
    assert!(
        text(&unknown).contains("init takes --auto or --tokens"),
        "{}",
        text(&unknown)
    );
}
