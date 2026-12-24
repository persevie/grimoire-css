//! A `<style>` block excludes its CSS, and only a block. A `<style` that is not a tag, or a block that never
//! closes, does not hide the rest of the file. The same bytes give the same result under each extension.
use serde_json::json;
use std::{fs, process::Command};
use tempfile::tempdir;

const EXTENSIONS: [&str; 4] = ["html", "ts", "md", "txt"];

fn built_spells(extension: &str, text: &str) -> String {
    let root = tempdir().unwrap();
    let name = format!("input.{extension}");
    let config = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(
        &config,
        serde_json::to_vec(&json!({"projects": [{"inputPaths": [name], "output": "dist/x.css"}]}))
            .unwrap(),
    )
    .unwrap();
    fs::write(root.path().join(&name), text).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root.path())
        .arg("build")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{extension} {text:?}: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    fs::read_to_string(root.path().join("dist/x.css")).unwrap_or_default()
}

fn has(css: &str, declaration: &str) -> bool {
    css.contains(&format!("{{{declaration};}}")) || css.contains(&format!("{{{declaration}}}"))
}

fn check(text: &str, found: &[&str], excluded: &[&str]) {
    for extension in EXTENSIONS {
        let css = built_spells(extension, text);
        for declaration in found {
            assert!(
                has(&css, declaration),
                "{extension}: {declaration} lost in {text:?}: {css}"
            );
        }
        for declaration in excluded {
            assert!(
                !has(&css, declaration),
                "{extension}: {declaration} from CSS in {text:?}: {css}"
            );
        }
    }
}

#[test]
fn a_real_style_block_excludes_its_css() {
    check(
        "<style>color:red</style> gap:8px",
        &["gap:8px"],
        &["color:red"],
    );
    check(
        "<style>a{margin:0;top:0}</style>\n<p class=\"gap:8px\"></p>",
        &["gap:8px"],
        &["top:0"],
    );
    check(
        "<style media=\"print\">\ncolor:red\n</style>\ngap:8px",
        &["gap:8px"],
        &["color:red"],
    );
    check(
        "<p><style>color:red</style></p> gap:8px",
        &["gap:8px"],
        &["color:red"],
    );
}

#[test]
fn a_type_argument_named_style_is_not_a_block() {
    check("const x: Array<style> = [\"gap:8px\"];", &["gap:8px"], &[]);
    check(
        "function f<style>(a: style) { return \"gap:8px\"; }",
        &["gap:8px"],
        &[],
    );
}

#[test]
fn a_comparison_with_style_is_not_a_block() {
    check(
        "const r = a <style && b > c ? \"gap:8px\" : \"\";",
        &["gap:8px"],
        &[],
    );
    check(
        "if (a<style || b>c) { x = \"gap:8px\"; }",
        &["gap:8px"],
        &[],
    );
}

#[test]
fn a_later_unrelated_closing_tag_does_not_change_the_decision() {
    let later = "\nconst s = \"</style>\";\nconst t = \"left:1px\";";
    for start in [
        "const x: Array<style> = [\"gap:8px\"];",
        "const r = a <style && b > c ? \"gap:8px\" : \"\";",
        "if (a<style || b>c) { x = \"gap:8px\"; }",
    ] {
        check(&format!("{start}{later}"), &["gap:8px", "left:1px"], &[]);
        check(
            &format!("{start}\n</style>\ntop:2px"),
            &["gap:8px", "top:2px"],
            &[],
        );
    }
}

#[test]
fn a_style_block_that_never_closes_does_not_hide_the_rest() {
    check(
        "The <style> tag is old.\n\nThen gap:8px here.",
        &["gap:8px"],
        &[],
    );
    check(
        "<style>a{top:0}\n<p class=\"gap:8px\"></p>",
        &["gap:8px"],
        &[],
    );
    check(
        "<style>\n\"left:1px\" gap:8px",
        &["gap:8px", "left:1px"],
        &[],
    );
}

/// An attribute-free `<style>` immediately after a word is ambiguous. Its CSS can contribute unused rules.
#[test]
fn a_style_without_attributes_after_a_word_is_not_a_block() {
    check(
        "text<style>color:red</style> gap:8px",
        &["gap:8px", "color:red"],
        &[],
    );
    // With an attribute it is a tag.
    check(
        "text<style id=\"a\">color:red</style> gap:8px",
        &["gap:8px"],
        &["color:red"],
    );
}

/// The other price: a `<style>` named in prose is a tag, so a later real `</style>` closes it, as in HTML.
#[test]
fn a_style_named_in_prose_before_a_closing_tag_excludes_the_text_between() {
    check(
        "The <style> tag holds color:red and more.\n\n</style> Then gap:8px here.",
        &["gap:8px"],
        &["color:red"],
    );
}
