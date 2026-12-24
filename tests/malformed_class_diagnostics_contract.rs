//! Diagnostics for malformed classes and misplaced spell tokens.
use grimoire_css_lib::AGENT_REFERENCE;
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn project(file: &str, text: &str) -> tempfile::TempDir {
    let root = tempdir().unwrap();
    let config = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(root.path().join(file), text).unwrap();
    fs::write(
        &config,
        serde_json::to_vec(&serde_json::json!({
            "projects": [{"projectName":"main", "inputPaths":[file], "output":"dist/main.css"}]
        }))
        .unwrap(),
    )
    .unwrap();
    root
}

/// The CLI build output, stdout and stderr, and whether it succeeded.
fn cli_build(root: &Path) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root)
        .arg("build")
        .output()
        .unwrap();
    (
        output.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
    )
}

// Two pairs of braces stop the build before CSS generation, with the spell that has one pair.
#[test]
fn a_clause_in_two_pairs_of_braces_is_rejected_with_one_pair() {
    for (spell, fixed) in [
        ("{{:hover}}color:red", "{:hover}color:red"),
        (
            "{{#billing-monthly:checked_+_&}}background-color:white",
            "{#billing-monthly:checked_+_&}background-color:white",
        ),
    ] {
        let root = project("index.html", &format!("<p class=\"{spell}\">x</p>"));
        let (ok, output) = cli_build(root.path());
        assert!(!ok, "{spell}: {output}");
        assert!(output.contains("two pairs of braces"), "{spell}: {output}");
        assert!(
            output.contains(&format!("Correct: {fixed}")),
            "{spell}: {output}"
        );
        assert!(
            !output.contains("Invalid CSS generated"),
            "{spell}: {output}"
        );
        let root = project("index.html", &format!("<p class=\"{fixed}\">x</p>"));
        assert!(cli_build(root.path()).0, "{fixed}");
    }
}

// A class attribute written inside the value of another attribute gets a warning on HTML pages.
#[test]
fn a_class_attribute_inside_another_attribute_value_is_reported() {
    let page = "<main>\n  <article data-testid=\"feature-card class=\"padding:28px color:red\">x</article>\n</main>";
    let root = project("index.html", page);
    let (ok, output) = cli_build(root.path());
    assert!(ok, "{output}");
    assert!(
        output.lines().any(|l| l.contains("index.html:2:")
            && l.contains("data-testid")
            && l.contains("data-testid=\"feature-card\" class=\"")),
        "{output}"
    );
    // The same bytes in a file that is not a page get no warning.
    let root = project("notes.md", page);
    let (ok, output) = cli_build(root.path());
    assert!(ok && !output.contains("data-testid"), "{output}");
}

// Ordinary attributes before class are not reported.
#[test]
fn ordinary_attributes_before_class_are_not_reported() {
    for page in [
        "<input required class=\"color:red\">",
        "<a href=\"#\" title=\"x\" class=\"color:red\">x</a>",
        "<p title=\"write class= here\" class=\"color:red\">x</p>",
        "<p data-x=\"\" class=\"color:red\">x</p>",
        "<div class=\"color:red\"><span class=\"gap:8px\"></span></div>",
    ] {
        let root = project("index.html", page);
        let (ok, output) = cli_build(root.path());
        assert!(ok && !output.contains("warning"), "{page}: {output}");
    }
}

// The guide says what a built-in animation does is not in its name, and how to see it.
#[test]
fn the_guide_says_how_to_see_a_built_in_animation() {
    assert!(AGENT_REFERENCE.contains("About 730 animations are built in"));
    assert!(AGENT_REFERENCE.contains("pulse scales the element"));
    assert!(AGENT_REFERENCE.contains("grimoire_css explain animation:pulse_1s"));
}
