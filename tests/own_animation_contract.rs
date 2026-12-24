//! The project's own `grimoire/animations/<name>.css` replaces a built-in
//! animation with the same name; other built-in animations stay available.
//! An animation file with other CSS stops the build with the fix.
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

const OWN_PULSE: &str = "@keyframes pulse { 0%, 100% { opacity: 1; } 50% { opacity: 0.4; } }\n";

fn build(spells: &str) -> String {
    let root = project(OWN_PULSE, spells);
    run(root.path(), &["build"]);
    fs::read_to_string(root.path().join("dist/styles.css")).unwrap()
}

fn project(animation: &str, spells: &str) -> tempfile::TempDir {
    let root = tempdir().unwrap();
    let config = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::create_dir_all(root.path().join("grimoire/animations")).unwrap();
    fs::write(root.path().join("grimoire/animations/pulse.css"), animation).unwrap();
    fs::write(
        &config,
        r#"{"projects": [{"inputPaths": ["index.html"], "output": "dist/styles.css"}]}"#,
    )
    .unwrap();
    fs::write(
        root.path().join("index.html"),
        format!("<span class=\"{spells}\"></span>"),
    )
    .unwrap();
    root
}

fn run(root: &Path, args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn own_animation_replaces_the_built_in_animation_with_the_same_name() {
    for spell in ["animation:pulse_1.6s_infinite", "animation-name:pulse"] {
        let css = build(spell);
        assert!(css.contains("opacity: 0.4"), "{spell}: {css}");
        assert!(!css.contains("scale3d"), "{spell}: {css}");
        assert_eq!(css.matches("@keyframes pulse").count(), 1, "{spell}: {css}");
    }
}

#[test]
fn other_built_in_animations_stay_available() {
    let css = build("animation:pulse_1.6s_infinite animation:bounce_1s");
    assert!(css.contains("@keyframes bounce"), "{css}");
    assert!(css.contains("opacity: 0.4"), "{css}");
}

#[test]
fn other_css_in_an_animation_file_stops_the_build_with_the_fix() {
    // The animation file must reject an @media block that would silently lose to a spell.
    let animation = format!(
        "{OWN_PULSE}@media (prefers-reduced-motion: reduce) {{ .dot {{ animation: none; opacity: 1; }} }}\n"
    );
    let root = project(&animation, "animation:pulse_1.6s_infinite");
    let output = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root.path())
        .arg("build")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let out = String::from_utf8_lossy(&output.stdout);
    for expected in [
        "An animation file can hold only @keyframes.",
        "pulse.css:2:1",
        "help: Keep only @keyframes pulse {…} in grimoire/animations/pulse.css.",
        "(prefers-reduced-motion:reduce)__animation:none",
    ] {
        assert!(out.contains(expected), "{expected}: {out}");
    }
    assert!(!root.path().join("dist/styles.css").exists());
}
