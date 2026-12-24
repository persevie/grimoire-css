//! An HTML text element (`title`, `textarea`, `xmp`, `iframe`, `noembed`, `noframes`, `noscript`)
//! makes its content text only after a valid header and with a matching closing tag. A false or unclosed opening
//! tag does not change how later `<style>` blocks and `style` attributes are excluded. The same bytes give the
//! same result under each extension.
use serde_json::json;
use std::{fs, process::Command};
use tempfile::tempdir;

const EXTENSIONS: [&str; 4] = ["html", "ts", "md", "txt"];
const TEXT_ELEMENTS: [&str; 7] = [
    "title", "textarea", "xmp", "iframe", "noembed", "noframes", "noscript",
];
/// A real block and a real attribute after the tested tag: their CSS must stay excluded.
const LATER_CSS: &str =
    "\n<style>top:1px</style>\n<b style=\"left:2px\"></b>\n<i class=\"gap:8px\"></i>";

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

/// The later CSS stays excluded and the later spell stays found.
fn later_css_unchanged(start: &str) {
    check(
        &format!("{start}{LATER_CSS}"),
        &["gap:8px"],
        &["top:1px", "left:2px"],
    );
}

#[test]
fn a_closed_text_element_keeps_the_spells_in_its_text() {
    for name in TEXT_ELEMENTS {
        check(
            &format!("<{name}><style>color:red</style></{name}>{LATER_CSS}"),
            &["color:red", "gap:8px"],
            &["top:1px", "left:2px"],
        );
    }
    check(
        "<TEXTAREA name=\"a\" rows=3><b style=\"color:red\"></b></TextArea >",
        &["color:red"],
        &[],
    );
    check(
        "<html><head><title>it's \"<style>color:red</style></title></head></html>",
        &["color:red"],
        &[],
    );
}

#[test]
fn an_unclosed_text_element_does_not_change_later_style_blocks() {
    for name in TEXT_ELEMENTS {
        later_css_unchanged(&format!("<{name}>"));
        later_css_unchanged(&format!("<p>Put the name in <{name}>.</p>"));
    }
}

#[test]
fn a_text_element_name_after_an_operand_is_not_a_tag_without_an_attribute() {
    for start in [
        "const x: Array<title> = [];",
        "const r = a<textarea || b;",
        "f(x)<title>",
    ] {
        later_css_unchanged(start);
        // A later closing tag does not prove the opening one.
        check(
            &format!("{start}<style>top:1px</style></title></textarea> gap:8px"),
            &["gap:8px"],
            &["top:1px"],
        );
    }
    // With a valid attribute it is a tag, as for `<style`.
    check(
        "text<title id=\"a\"><style>color:red</style></title>",
        &["color:red"],
        &[],
    );
}

#[test]
fn a_header_that_is_not_a_list_of_attributes_does_not_open_text() {
    for start in [
        "const r = a <title && b > c;",
        "x <textarea || y >",
        "text<title id=\"a\" && b>",
        "<xmp =a>",
    ] {
        check(
            &format!("{start}<style>top:1px</style></title></textarea></xmp> gap:8px"),
            &["gap:8px"],
            &["top:1px"],
        );
    }
}

#[test]
fn only_a_closing_tag_of_the_same_name_closes_the_text() {
    // `</titles>` and `</textarea>` are other names: `<title>` stays unproven.
    later_css_unchanged("<title>a</titles></textarea></title-x>");
    // Inside a proven element they are text, up to the real closing tag.
    check(
        "<title><style>color:red</style></titles></textarea></title>",
        &["color:red"],
        &[],
    );
}

/// Quotes in the text of the element are text. They do not hide its closing tag, with or without
/// surrounding markup, and the `<style>` bytes in that text stay a source of spells.
#[test]
fn quotes_in_the_text_do_not_hide_the_closing_tag() {
    for text in [
        "<textarea>\"<style>color:red</style></textarea>\"",
        "<div><textarea>\"<style>color:red</style></textarea>\"</div>",
    ] {
        check(text, &["color:red"], &[]);
    }
}

/// Without evidence of source code before the tag, a closing tag inside
/// a later source string closes the element, and the CSS between is text.
#[test]
fn a_closing_tag_in_a_later_string_still_closes_the_text() {
    check(
        "x = <textarea>; const u = \"<style>top:1px</style>\"; const v = \"</textarea>\"; gap:8px",
        &["gap:8px", "top:1px"],
        &[],
    );
}

/// A self-closing `/` is a parse error on an HTML text element and closes a JSX element: the header is not valid.
/// In HTML `<textarea/>…</textarea>` is markup, so its `<style>` is excluded.
#[test]
fn a_self_closing_text_element_does_not_open_text() {
    for start in [
        "const a = <textarea value={v}/>;",
        "const a = <textarea/>;",
        "<div className={x}><title /></div>",
    ] {
        later_css_unchanged(start);
    }
    check(
        "<textarea/><style>color:red</style></textarea> gap:8px",
        &["gap:8px"],
        &["color:red"],
    );
}

#[test]
fn accepted_jsx_does_not_open_html_text() {
    for text in [
        "const a = <><textarea>{\"<style>top:1px</style>\"}</textarea></>;",
        "const a = <div {...p}><title>{\"<style>top:1px</style>\"}</title></div>;",
        "const a = <textarea {...p}>{\"<style>top:1px</style>\"}</textarea>;",
    ] {
        check(&format!("{text} gap:8px"), &["gap:8px"], &["top:1px"]);
    }
}

/// Without JSX syntax the scanner reads the string as HTML element text.
#[test]
fn a_text_element_without_jsx_evidence_is_html() {
    check(
        "const a = <textarea>{\"<style>top:1px</style>\"}</textarea>;",
        &["top:1px"],
        &[],
    );
}

/// `plaintext` has no closing tag, so it never opens text. In HTML its `<style>` is excluded.
#[test]
fn plaintext_does_not_open_text() {
    later_css_unchanged("<plaintext>");
    check("<plaintext><style>color:red</style>", &[], &["color:red"]);
}

#[test]
fn a_text_element_in_a_string_or_template_keeps_the_string_rules() {
    later_css_unchanged("const s = \"<title>\"; const t = `<textarea>${x}`;");
    check(
        "const t = `<textarea><style>top:1px</style></textarea>`; const s = \"gap:8px\";",
        &["gap:8px"],
        &["top:1px"],
    );
}
