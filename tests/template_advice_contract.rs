//! A spell that a template language takes before the browser gets a build warning, by
//! the extension of the file.

use grimoire_css_lib::{BuildOptions, build_with};
use serde_json::json;
use std::{collections::BTreeSet, fs, path::Path, process::Command, process::Output};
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

fn project(files: &[(&str, &str)]) -> TempDir {
    let root = tempdir().unwrap();
    let config_path = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    let mut inputs = Vec::new();
    for (name, content) in files {
        fs::write(root.path().join(name), content).unwrap();
        inputs.push(name.to_string());
    }
    fs::write(
        &config_path,
        serde_json::to_vec(&json!({
            "projects": [{"inputPaths": inputs, "output": "dist/styles.css"}]
        }))
        .unwrap(),
    )
    .unwrap();
    root
}

/// Code, file name and token of each warning of a build.
fn warnings(root: &Path) -> BTreeSet<(String, String, String)> {
    build_with(root, &BuildOptions::default())
        .unwrap()
        .spell_warnings
        .iter()
        .map(|warning| {
            (
                warning.code.to_string(),
                warning
                    .path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                warning.token.clone(),
            )
        })
        .collect()
}

const HOVER: &str = "{:hover}color:red";
const SIBLING: &str = "{#more:checked~&}display:block";

#[test]
fn a_clause_in_a_literal_class_of_a_svelte_file_gives_a_warning() {
    let root = project(&[
        (
            "Literal.svelte",
            "<a class=\"display:flex {:hover}color:red\">x</a>\n",
        ),
        (
            "Expression.svelte",
            "<a class={\"{:hover}color:blue\"}>x</a>\n<a class={['gap:8px', '{:focus}color:green']}>y</a>\n",
        ),
        ("page.html", "<a class=\"{:hover}color:navy\">x</a>\n"),
    ]);
    assert_eq!(
        warnings(root.path()),
        BTreeSet::from([(
            "svelte_literal_clause".to_string(),
            "Literal.svelte".to_string(),
            HOVER.to_string()
        )])
    );
    let output = cli(root.path(), &["build"]);
    let shown = text(&output);
    assert!(output.status.success(), "{shown}");
    assert!(
        shown.contains("Literal.svelte:1:24: Svelte reads '{' in class=\"…\" as code, so '{:hover}color:red' does not reach the page. Write the value as a string: class={\"{:hover}color:red\"}."),
        "{shown}"
    );
    // The set of spells and the CSS do not depend on the advice.
    let css = fs::read_to_string(root.path().join("dist/styles.css")).unwrap();
    for rule in [
        ":hover{color:red;}",
        ":hover{color:blue;}",
        ":focus{color:green;}",
        ":hover{color:navy;}",
        "{display:flex;}",
        "{gap:8px;}",
    ] {
        assert!(css.contains(rule), "{rule}: {css}");
    }
}

#[test]
fn a_clause_that_starts_with_a_hash_in_a_jinja_file_gives_a_warning() {
    let literal = format!("<p class=\"{SIBLING}\">x</p>\n");
    let raw = format!("<p class=\"{{% raw %}} {SIBLING} {{% endraw %}}\">x</p>\n");
    let other = "<p class=\"{:is(#more):checked~&}display:grid\">x</p>\n";
    let root = project(&[
        ("a.njk", &literal),
        ("b.jinja", &literal),
        ("c.j2", &literal),
        ("d.jinja2", &literal),
        ("e.twig", &literal),
        ("raw.njk", &raw),
        ("other.njk", other),
        ("page.html", &literal),
        ("page.liquid", &literal),
    ]);
    let expected = ["a.njk", "b.jinja", "c.j2", "d.jinja2", "e.twig"]
        .map(|file| {
            (
                "template_comment_clause".to_string(),
                file.to_string(),
                SIBLING.to_string(),
            )
        })
        .into_iter()
        .collect::<BTreeSet<_>>();
    assert_eq!(warnings(root.path()), expected);
    let shown = text(&cli(root.path(), &["build", "--dry-run"]));
    assert!(
        shown.contains("'{#' starts a comment in this template language, so '{#more:checked~&}display:block' does not reach the page."),
        "{shown}"
    );
    assert!(shown.contains("{% raw %} … {% endraw %}"), "{shown}");
}

#[test]
fn the_guide_topic_describes_both_cases_and_stays_out_of_the_handbook() {
    // The spells of the topic are the spells of the tests above.
    let root = tempdir().unwrap();
    let guide = text(&cli(root.path(), &["guide", "frameworks"]));
    for part in [
        "<a class={\"{:hover}color:red\"}>",
        "<a class={['display:flex', '{:hover}color:red']}>",
        "{% raw %} {#more:checked~&}display:block {% endraw %}",
        "{:is(#more):checked~&}display:block",
        "Twig, Blade, ERB and Pug are not tested.",
    ] {
        assert!(guide.contains(part), "guide lacks {part}: {guide}");
    }
    assert!(text(&cli(root.path(), &["guide", "--help"])).contains("  frameworks "));
    assert!(!text(&cli(root.path(), &["guide"])).contains("Spells in template languages"));
}
