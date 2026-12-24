//! Build summaries include warnings for suspicious classes without failing the build.
use grimoire_css_lib::build;
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn project(html: &str) -> tempfile::TempDir {
    let root = tempdir().unwrap();
    let config = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(root.path().join("index.html"), html).unwrap();
    fs::write(
        &config,
        serde_json::to_vec(&serde_json::json!({
            "projects": [{"projectName":"main", "inputPaths":["index.html"], "output":"dist/main.css"}]
        }))
        .unwrap(),
    )
    .unwrap();
    root
}

#[test]
fn build_returns_outputs_spell_uses_and_spell_warnings() {
    let root = project(
        "<div class=\"display:flex gap:8px card__title [--x:1] md:flex\">\n  <span class=\"{:hover}colr:red opacity:1\"></span>\n</div>",
    );
    let summary = build(root.path()).unwrap();
    assert_eq!(summary.outputs, vec![root.path().join("dist/main.css")]);
    assert_eq!(summary.spell_uses, 4);
    assert!(summary.projects_without_spells.is_empty());
    assert_eq!(
        summary
            .spell_warnings
            .iter()
            .map(|w| (w.line, w.column, w.token.as_str()))
            .collect::<Vec<_>>(),
        vec![(2, 16, "{:hover}colr:red")]
    );
    // The ignored token does not stop the build or change the CSS of real spells.
    let css = fs::read_to_string(root.path().join("dist/main.css")).unwrap();
    assert!(css.contains("opacity:1"), "{css}");
}

#[test]
fn ordinary_classes_are_not_reported() {
    let root =
        project("<div class=\"card card__title [--x:1] md:flex btn-primary color:red\"></div>");
    let summary = build(root.path()).unwrap();
    assert!(summary.spell_warnings.is_empty(), "{summary:?}");
    assert_eq!(summary.spell_uses, 1);
}

#[test]
fn projects_without_spells_are_listed() {
    let root = project("<div class=\"grid gap-4\"></div>");
    let summary = build(root.path()).unwrap();
    assert_eq!(
        summary.projects_without_spells,
        vec![("main".to_string(), 1)]
    );
}

#[test]
fn cli_prints_the_spell_warning_and_succeeds() {
    let root = project("<span class=\"{:hover}colr:red opacity:1\"></span>");
    let output = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root.path())
        .arg("build")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("warning: index.html:1:14: 'colr' is not a known CSS property"),
        "{stdout}"
    );
    assert!(stdout.contains("Did you mean color?"), "{stdout}");
    assert!(Path::new(&root.path().join("dist/main.css")).exists());
}

#[test]
fn a_build_without_matched_inputs_says_so() {
    let root = project("<div></div>");
    let config = root.path().join("grimoire/config/grimoire.config.json");
    fs::write(
        &config,
        serde_json::to_vec(&serde_json::json!({
            "projects": [{"projectName":"main", "inputPaths":["missing/*.html"], "output": "dist/"}]
        }))
        .unwrap(),
    )
    .unwrap();
    let summary = build(root.path()).unwrap();
    assert!(summary.outputs.is_empty());
    assert!(summary.messages(root.path())[0].starts_with("Wrote no project output"));
}

#[test]
fn init_writes_only_the_keys_it_sets() {
    let root = tempdir().unwrap();
    grimoire_css_lib::init(root.path()).unwrap();
    let config: serde_json::Value = serde_json::from_slice(
        &fs::read(root.path().join("grimoire/config/grimoire.config.json")).unwrap(),
    )
    .unwrap();
    let keys: Vec<_> = config.as_object().unwrap().keys().cloned().collect();
    // serde_json sorts keys; `shared` holds the reset.
    assert_eq!(keys, ["$schema", "projects", "shared"]);
    assert!(
        !fs::read_to_string(root.path().join("grimoire/config/grimoire.config.json"))
            .unwrap()
            .contains("null")
    );
}

// Code fragments with an unclosed leading group are not spell-like.
#[test]
fn regex_fragments_in_class_attributes_give_no_warning() {
    let root = project(
        "<script>const name = registry.match(/class=\"([^\"]+)\"/); const n = text.match(/class=\"(.*?)\"/);</script>\n\
<span class=\"{parent:hover}& opacity:1\"></span>",
    );
    let summary = build(root.path()).unwrap();
    assert!(summary.spell_warnings.is_empty(), "{summary:?}");
}

#[test]
fn session_builds_report_summary_warnings() {
    use grimoire_css_lib::{
        BuildSession, Cancellation, Change, ChangeSet, SessionDiagnostic, SessionOptions,
    };
    let root = project("<div class=\"grid gap-4\"></div>");
    // A session reads existing settings only; it creates no .browserslistrc.
    fs::write(root.path().join(".browserslistrc"), "defaults").unwrap();
    let cancel = Cancellation::default();
    let mut session = BuildSession::open(root.path(), SessionOptions::default()).unwrap();
    let messages = |report: grimoire_css_lib::BuildReport| -> Vec<String> {
        report
            .diagnostics
            .into_iter()
            .filter_map(|d| match d {
                SessionDiagnostic::Message(m) => Some(m),
                SessionDiagnostic::StaleDocuments(_) => None,
            })
            .collect()
    };
    let first = messages(session.build(&cancel).unwrap());
    assert!(
        first
            .iter()
            .any(|m| m.starts_with("Project 'main': found no spells in 1 input file(s)")),
        "{first:?}"
    );
    assert!(
        !first.iter().any(|m| m.starts_with("Compiled")),
        "{first:?}"
    );

    let index = root.path().join("index.html");
    fs::write(&index, "<span class=\"{:hover}colr:red opacity:1\"></span>").unwrap();
    let changed = messages(
        session
            .apply(
                ChangeSet {
                    changes: vec![Change::PathChanged(index)],
                },
                &cancel,
            )
            .unwrap(),
    );
    assert!(
        changed
            .iter()
            .any(|m| m.contains("'colr' is not a known CSS property")),
        "{changed:?}"
    );
    assert!(
        !changed.iter().any(|m| m.contains("found no spells")),
        "{changed:?}"
    );
}

fn cli_build(root: &Path) -> Vec<String> {
    let output = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root)
        .arg("build")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .skip(1)
        .map(str::to_string)
        .collect()
}

// A clean build gives one line per output and one line that says what was checked.
#[test]
fn a_clean_build_lists_each_output_and_what_it_checked() {
    let root = project(
        "<head><link rel=\"stylesheet\" href=\"dist/main.css\"></head>\
<a class=\"color:red {:hover}color:blue md__gap:8px lg__gap:12px print__color:black {:checked_~_span}color:green\"></a>",
    );
    assert_eq!(
        cli_build(root.path()),
        [
            "- Wrote dist/main.css: 6 spells; @media from 768px, 1024px; print; states hover, checked.",
            "- Checked: configured HTML inputs link to the CSS outputs. No repeated classes or conflicting properties under identical conditions. \
             Root-relative stylesheet URLs assume the project root is served at /. \
             If you copy or move HTML, open the delivered pages and check that their stylesheets load.",
        ]
    );
}

#[test]
fn a_root_relative_stylesheet_link_names_the_serving_assumption() {
    let root = project("");
    let dist = root.path().join("dist");
    fs::create_dir_all(&dist).unwrap();
    fs::write(
        dist.join("index.html"),
        "<link rel=\"stylesheet\" href=\"/dist/main.css\"><p class=\"color:navy\">Opening hours</p>",
    )
    .unwrap();
    fs::write(
        root.path().join("grimoire/config/grimoire.config.json"),
        r#"{"projects":[{"inputPaths":["dist/index.html"],"output":"dist/main.css"}]}"#,
    )
    .unwrap();

    let lines = cli_build(root.path());
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(lines[1].contains("configured HTML inputs link to the CSS outputs"));
    assert!(
        lines[1].contains("Root-relative stylesheet URLs assume the project root is served at /.")
    );
    assert_eq!(
        lines[2],
        "- dist/index.html uses a site-root URL for dist/main.css. If the served root changes, rebase links from each delivered page. A page beside the CSS uses href=\"./main.css\"."
    );
    assert!(
        fs::read_to_string(dist.join("main.css"))
            .unwrap()
            .contains("color:navy")
    );
}

#[test]
fn an_external_stylesheet_keeps_the_missing_link_report_without_site_root_advice() {
    let root = project(
        "<link rel=\"stylesheet\" href=\"//example.test/dist/main.css\"><p class=\"color:navy\">Opening hours</p>",
    );
    let lines = cli_build(root.path());
    assert!(
        lines
            .iter()
            .any(|line| line.contains("index.html does not link dist/main.css"))
    );
    assert!(
        lines
            .iter()
            .all(|line| !line.contains("uses a site-root URL"))
    );
}

#[test]
fn clean_link_summary_prompts_verification_of_copied_html() {
    let html = "<head><link rel=\"stylesheet\" href=\"dist/main.css\"></head>\
<p class=\"color:red\">Room available</p>";
    let root = project(html);
    let dist = root.path().join("dist");
    fs::create_dir_all(&dist).unwrap();
    fs::write(dist.join("index.html"), html).unwrap();

    let lines = cli_build(root.path());
    assert!(
        lines[1].starts_with("- Checked: configured HTML inputs link to the CSS outputs."),
        "{lines:?}"
    );
    assert!(
        lines[1].ends_with(
            "If you copy or move HTML, open the delivered pages and check that their stylesheets load."
        ),
        "{lines:?}"
    );
    assert!(dist.join("main.css").is_file());
    assert!(!dist.join("dist/main.css").exists());
    assert_eq!(fs::read_to_string(dist.join("index.html")).unwrap(), html);
}

#[test]
fn clean_summary_scopes_conflict_check_when_different_states_can_overlap() {
    let root = project(concat!(
        "<head><link rel=\"stylesheet\" href=\"dist/main.css\"></head>",
        "<button class=\"{:hover}color:blue {:focus}color:red\">Edit</button>"
    ));
    let lines = cli_build(root.path());
    assert!(
        lines.iter().any(|line| line
            .contains("No repeated classes or conflicting properties under identical conditions.")),
        "{lines:?}"
    );
    let css = fs::read_to_string(root.path().join("dist/main.css")).unwrap();
    let focus = css.find(":focus{color:red").unwrap();
    let hover = css.find(":hover{color:blue").unwrap();
    assert!(focus < hover, "{css}");
}

// A page that does not link its CSS gets the link to add, and the line "Checked" goes away.
#[test]
fn a_page_without_its_link_gets_the_link_to_add() {
    let root = project("<div class=\"color:red\"></div>");
    let lines = cli_build(root.path());
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(
        lines[1],
        "- index.html does not link dist/main.css. Add <link rel=\"stylesheet\" href=\"dist/main.css\"> to its <head>."
    );
}

#[test]
fn stylesheet_link_checks_read_literal_html_tags_and_attributes() {
    for (markup, linked) in [
        (
            r#"<a title=foo' bar=b><link rel=stylesheet href=dist/main.css>"#,
            true,
        ),
        (r#"</! <link rel=stylesheet href=dist/main.css>>"#, false),
        (
            r#"<math><annotation-xml encoding="application/xhtml+xml"><svg><g><br><![CDATA[ ]><link rel=stylesheet href=dist/main.css>]]></annotation-xml></math>"#,
            false,
        ),
        (
            r#"<link rel="preload" as="style" title="stylesheet" href="dist/main.css">"#,
            false,
        ),
        (
            r#"<!-- <link rel="stylesheet" href="dist/main.css"> -->"#,
            false,
        ),
        (r#"<!--><link rel="stylesheet" href="dist/main.css">"#, true),
        (
            r#"<!---><link rel="stylesheet" href="dist/main.css">"#,
            true,
        ),
        (
            r#"<!-- embedded <link rel=stylesheet href=wrong.css> --!><link rel=stylesheet href=dist/main.css>"#,
            true,
        ),
        (
            r#"<link rel="stylesheet" data-href="dist/main.css" href="other.css">"#,
            false,
        ),
        (
            r#"<script>const example = '<link rel="stylesheet" href="dist/main.css">';</script>"#,
            false,
        ),
        (
            r#"<head><noscript><link rel=stylesheet href=dist/main.css></noscript></head>"#,
            false,
        ),
        (
            r#"<head><noscript><link rel=stylesheet href=wrong.css></noscript><link rel=stylesheet href=dist/main.css></head>"#,
            true,
        ),
        (
            r#"<script><!--<script></script><link rel=stylesheet href=dist/main.css>--></script>"#,
            false,
        ),
        (
            r#"<script><!--<script></script><link rel=stylesheet href=wrong.css>--></script><link rel=stylesheet href=dist/main.css>"#,
            true,
        ),
        (
            r#"<template><template><link rel="stylesheet" href="dist/main.css"></template></template>"#,
            false,
        ),
        (
            r#"<link rel="stylesheet" media="(width > 300px)" href="dist/main.css">"#,
            true,
        ),
        (r#"<LiNk HREF=dist/main.css REL="  STYLEsheet  ">"#, true),
        (
            r#"<svg><title/></svg><link rel=stylesheet href=dist/main.css>"#,
            true,
        ),
        (
            r#"<svg><foreignObject><title/><link rel=stylesheet href=dist/main.css></title></foreignObject></svg>"#,
            false,
        ),
        (
            r#"<svg><foreignObject><link rel=stylesheet href=dist/main.css></foreignObject></svg>"#,
            true,
        ),
        (
            r#"<svg><link rel=stylesheet href=dist/main.css></link></svg>"#,
            false,
        ),
        (
            r#"<svg><g><p>Text</p><link rel=stylesheet href=dist/main.css></g></svg>"#,
            true,
        ),
        (
            r#"<svg><foreignObject><svg><g><div>Text</div><link rel=stylesheet href=dist/main.css></g></svg></foreignObject></svg>"#,
            true,
        ),
        (
            r#"<svg><font COLOR=red>Text</font><link rel=stylesheet href=dist/main.css></svg>"#,
            true,
        ),
        (
            r#"<svg><font data-color=red>Text</font><link rel=stylesheet href=dist/main.css></svg>"#,
            false,
        ),
        (
            r#"<svg><g></br><link rel=stylesheet href=dist/main.css></g></svg>"#,
            true,
        ),
        (
            r#"<math><mrow><p>Text</p><link rel=stylesheet href=dist/main.css></mrow></math>"#,
            true,
        ),
        (
            r#"<svg><![CDATA[<p>Text</p><link rel=stylesheet href=dist/main.css>]]></svg>"#,
            false,
        ),
        (
            r#"<svg><![CDATA[<p>Text</p><link rel=stylesheet href=wrong.css>]]></svg><link rel=stylesheet href=dist/main.css>"#,
            true,
        ),
        (
            r#"<svg><g><p>Text</p><![CDATA[> <link rel=stylesheet href=dist/main.css>]]></g></svg>"#,
            true,
        ),
        (
            r#"<svg data-x= /><![CDATA[> <link rel=stylesheet href=dist/main.css>]]></svg>"#,
            false,
        ),
        (
            r#"<math data-x= /><![CDATA[> <link rel=stylesheet href=dist/main.css>]]></math>"#,
            false,
        ),
        (
            r#"<svg data-x=/><![CDATA[> <link rel=stylesheet href=dist/main.css>]]></svg>"#,
            false,
        ),
        (
            r#"<svg data-x=foo /><![CDATA[> <link rel=stylesheet href=dist/main.css>]]>"#,
            true,
        ),
        (
            r#"<svg data-x="" /><![CDATA[> <link rel=stylesheet href=dist/main.css>]]>"#,
            true,
        ),
        (
            r#"<svg data-x="" / ><![CDATA[> <link rel=stylesheet href=dist/main.css>]]></svg>"#,
            false,
        ),
        (
            r#"<svg data-x= /><![CDATA[> <link rel=stylesheet href=other.css>]]></svg><link rel=stylesheet href=dist/main.css>"#,
            true,
        ),
        (
            r#"<svg><![CDATA[> <title><link rel=stylesheet href=dist/main.css></title>]]></svg>"#,
            false,
        ),
        (
            r#"<svg><![CDATA[> <title><link rel=stylesheet href=wrong.css></title>]]></svg><link rel=stylesheet href=dist/main.css>"#,
            true,
        ),
        (
            r#"<svg><title><![CDATA[> <link rel=stylesheet href=dist/main.css>]]></title></svg>"#,
            false,
        ),
        (
            r#"<svg><script><![CDATA[const t = '</script><title><link rel=stylesheet href=dist/main.css></title>';]]></script></svg>"#,
            false,
        ),
        (
            r#"<svg><style><![CDATA[.x{content:"</style><title><link rel=stylesheet href=dist/main.css></title>"}]]></style></svg>"#,
            false,
        ),
        (
            r#"<math><mtext><![CDATA[> <link rel=stylesheet href=dist/main.css>]]></mtext></math>"#,
            false,
        ),
        (
            r#"<math><annotation-xml encoding=text/html><![CDATA[> <link rel=stylesheet href=dist/main.css>]]></annotation-xml></math>"#,
            false,
        ),
        (
            r#"<math><mtext><span><span>Text</span><![CDATA[> <link rel=stylesheet href=dist/main.css>]]></span></mtext></math>"#,
            true,
        ),
        (
            r#"<math><mtext><span>Text</span><![CDATA[> <link rel=stylesheet href=dist/main.css>]]></mtext></math>"#,
            false,
        ),
        (
            r#"<svg><foreignObject><p>one<p>two</p><![CDATA[> <link rel=stylesheet href=dist/main.css>]]></foreignObject></svg>"#,
            false,
        ),
        (
            r#"<svg><foreignObject><p>one<div>two</div><![CDATA[> <link rel=stylesheet href=dist/main.css>]]></foreignObject></svg>"#,
            false,
        ),
        (
            r#"<svg><foreignObject><p>one<hr><![CDATA[> <link rel=stylesheet href=dist/main.css>]]></foreignObject></svg>"#,
            false,
        ),
        (
            r#"<svg><foreignObject><p><select><option>A</option><hr><option>B</option></select><![CDATA[><link rel=stylesheet href=dist/main.css>]]></p></foreignObject></svg>"#,
            true,
        ),
        (
            r#"<!doctype html><svg><foreignObject><p>one<table><tbody><tr><td>two</td></tr></tbody></table><![CDATA[><link rel=stylesheet href=dist/main.css>]]></foreignObject></svg>"#,
            false,
        ),
        (
            r#"<!DOCTYPE html SYSTEM "about:legacy-compat"><svg><foreignObject><p>one<table><tbody><tr><td>two</td></tr></tbody></table><![CDATA[><link rel=stylesheet href=dist/main.css>]]></foreignObject></svg>"#,
            false,
        ),
        (
            r#"<svg><foreignObject><p>one<table><tbody><tr><td>two</td></tr></tbody></table><![CDATA[><link rel=stylesheet href=dist/main.css>]]></p></foreignObject></svg>"#,
            true,
        ),
        (
            r#"<title/><link rel=stylesheet href=dist/main.css></title>"#,
            false,
        ),
        (
            r#"<math><mtext><link rel=stylesheet href=dist/main.css></mtext></math>"#,
            true,
        ),
        (
            r#"<math><annotation-xml encoding='APPLICATION/XHTML+XML'><link rel=stylesheet href=dist/main.css></annotation-xml></math>"#,
            true,
        ),
        (
            r#"<math><annotation-xml encoding='te&#X58;t&#47;html'><link rel=stylesheet href=dist/main.css></annotation-xml></math>"#,
            true,
        ),
        (
            r#"<math><annotation-xml encoding='application&sol;xhtml&plus;xml'><link rel=stylesheet href=dist/main.css></annotation-xml></math>"#,
            true,
        ),
        (
            r#"<math><annotation-xml encoding='text&#47;plain'><link rel=stylesheet href=dist/main.css></link></annotation-xml></math>"#,
            false,
        ),
        (
            r#"<math><annotation-xml encoding=text/plain><link rel=stylesheet href=dist/main.css></link></annotation-xml></math>"#,
            false,
        ),
        (
            r#"<math><mtext><mglyph><link rel=stylesheet href=dist/main.css></link></mglyph></mtext></math>"#,
            false,
        ),
        (
            r#"<math><mtext>Text</mtext><link rel=stylesheet href=dist/main.css></link></math>"#,
            false,
        ),
        (
            r#"<math><annotation-xml encoding=text/plain><svg><title><link rel=stylesheet href=dist/main.css></title></svg></annotation-xml></math>"#,
            true,
        ),
    ] {
        let root = project(&format!("{markup}<p class='color:red'></p>"));
        let lines = cli_build(root.path());
        assert_eq!(
            lines
                .iter()
                .any(|line| line.contains("configured HTML inputs link to the CSS outputs")),
            linked,
            "{markup}: {lines:?}"
        );
        assert_eq!(
            lines
                .iter()
                .any(|line| line.contains("does not link dist/main.css")),
            !linked,
            "{markup}: {lines:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn stylesheet_links_do_not_depend_on_the_first_alias_of_captured_bytes() {
    use std::os::unix::fs::symlink;

    for input_order in [
        ["original.txt", "index.html"],
        ["index.html", "original.txt"],
    ] {
        let root = project("");
        let root = root.path();
        fs::remove_file(root.join("index.html")).unwrap();
        fs::write(
            root.join("original.txt"),
            "<link rel=stylesheet href=dist/html.css><p class='gap:8px'></p>",
        )
        .unwrap();
        symlink("original.txt", root.join("index.html")).unwrap();
        let projects = input_order.map(|name| {
            let output = if name == "index.html" {
                "dist/html.css"
            } else {
                "dist/text.css"
            };
            serde_json::json!({"projectName": name, "inputPaths":[name], "output":output})
        });
        fs::write(
            root.join("grimoire/config/grimoire.config.json"),
            serde_json::to_vec(&serde_json::json!({"projects":projects})).unwrap(),
        )
        .unwrap();
        let lines = cli_build(root);
        assert!(
            lines
                .iter()
                .any(|line| line.contains("configured HTML inputs link to the CSS outputs")),
            "{lines:?}"
        );
        assert!(
            !lines.iter().any(|line| line.contains("does not link")),
            "{lines:?}"
        );
    }
}

// Two spells of one element that set the same property in the same state are named with
// their position; the same property in another area or state is no override.
#[test]
fn two_spells_with_the_same_property_and_state_on_one_element_are_reported() {
    let root = project(
        "<head><link rel=\"stylesheet\" href=\"dist/main.css\"></head>\n\
<p class=\"padding:8px md__padding:12px {:hover}padding:4px\"></p>\n\
<p class=\"color:red margin:0 color:blue\"></p>",
    );
    let summary = build(root.path()).unwrap();
    assert_eq!(summary.overrides.len(), 1, "{:?}", summary.overrides);
    let item = &summary.overrides[0];
    assert_eq!(
        (item.first.as_str(), item.second.as_str()),
        ("color:red", "color:blue")
    );
    assert_eq!((item.line, item.column), (3, 30));
    let lines = cli_build(root.path());
    assert!(
        lines.contains(
            &"- index.html:3:30: 'color:red' and 'color:blue' set the same property under identical conditions on one element. Check cascade priority, including !important. The later CSS rule wins if the other cascade criteria tie. Keep the spell that sets the intended value."
                .to_string()
        ),
        "{lines:?}"
    );
}

#[test]
fn conflict_warning_explains_why_an_earlier_important_rule_can_win() {
    let root = project(
        "<head><link rel=\"stylesheet\" href=\"dist/main.css\"></head>\n\
<p class=\"color:blue_!important color:red\"></p>",
    );
    let lines = cli_build(root.path());
    assert!(
        lines.iter().any(|line| {
            line.contains("'color:blue_!important' and 'color:red'")
                && line.contains("Check cascade priority, including !important.")
                && line.contains("The later CSS rule wins if the other cascade criteria tie.")
        }),
        "{lines:?}"
    );

    let css = fs::read_to_string(root.path().join("dist/main.css")).unwrap();
    let important = css.find("{color:blue !important;}").unwrap();
    let normal = css.find("{color:red;}").unwrap();
    assert!(important < normal, "{css}");
}

// A spell or scroll written two or more times in one class attribute is
// named with its position. The same token on another element is no repeat.
#[test]
fn a_spell_or_scroll_repeated_in_one_class_attribute_is_reported() {
    let root = project(
        "<head><link rel=\"stylesheet\" href=\"dist/main.css\"></head>\n\
<p class=\"plans midGrids color:red midGrids color:red\"></p>\n\
<p class=\"midGrids color:red\"></p>",
    );
    let summary = build(root.path()).unwrap();
    let repeats: Vec<_> = summary
        .overrides
        .iter()
        .map(|item| {
            (
                item.first.as_str(),
                item.second.as_str(),
                item.line,
                item.column,
            )
        })
        .collect();
    assert_eq!(
        repeats,
        [
            ("midGrids", "midGrids", 2, 36),
            ("color:red", "color:red", 2, 45)
        ]
    );
    let lines = cli_build(root.path());
    assert!(
        lines.contains(
            &"- index.html:2:36: 'midGrids' is in this class attribute two or more times. Remove the repeat. To use one {…} for more properties, join them with ';'."
                .to_string()
        ),
        "{lines:?}"
    );
}

#[test]
fn the_summary_shows_three_overrides_and_counts_the_others_in_all_files() {
    // The other overrides are counted, not written out.
    let root = tempdir().unwrap();
    fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
    fs::write(
        root.path().join("grimoire/config/grimoire.config.json"),
        r#"{"projects":[{"inputPaths":["*.html"],"output":"out/s.css"}]}"#,
    )
    .unwrap();
    for name in ["a", "b"] {
        fs::write(
            root.path().join(format!("{name}.html")),
            "<p class=\"color:red color:blue\"></p>\n<p class=\"gap:1px gap:2px\"></p>\n<p class=\"x x\"></p>\n",
        )
        .unwrap();
    }
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root.path())
        .arg("build")
        .output()
        .unwrap();
    let out = String::from_utf8(output.stdout).unwrap();
    assert!(output.status.success(), "{out}");
    assert!(
        out.contains("'color:red' and 'color:blue' set the same property"),
        "{out}"
    );
    assert!(out.contains("'x' is in this class attribute"), "{out}");
    assert!(
        out.contains("3 more repeated classes or conflicting spell pairs."),
        "{out}"
    );
}

#[test]
fn stylesheet_link_after_a_table_uses_html_document_mode() {
    let svg = r#"<svg><foreignObject><p>Para<table><tr><td>Data</table><![CDATA[ ]><link rel=stylesheet href=dist/main.css>]]></foreignObject></svg>"#;
    for (doctype, linked) in [
        ("", true),
        ("<!doctype html>", false),
        (
            r#"<!DOCTYPE HTML PUBLIC "-//W3C//DTD HTML 4.01//EN">"#,
            false,
        ),
        (
            r#"<!DOCTYPE HTML PUBLIC "-//W3C//DTD HTML 4.01 Transitional//EN" "loose.dtd">"#,
            false,
        ),
        (
            r#"<!DOCTYPE HTML PUBLIC "-//W3C//DTD HTML 4.01 Transitional//EN">"#,
            true,
        ),
        (
            r#"<!-- --!>&#32;<!DOCTYPE HTML SYSTEM "about:legacy-compat">"#,
            false,
        ),
    ] {
        let root = project(&format!(r#"{doctype}{svg}<p class="gap:8px"></p>"#));
        let lines = cli_build(root.path());
        assert_eq!(
            lines
                .iter()
                .any(|line| line.contains("configured HTML inputs link to the CSS outputs")),
            linked,
            "{doctype:?}: {lines:?}"
        );
    }
}

#[test]
fn stylesheet_links_follow_the_attached_body_after_frameset_recovery() {
    let link = r#"<link rel=stylesheet href=dist/main.css>"#;
    for (markup, linked) in [
        (
            format!(r#"<input type=hi&#100;den>{link}<frameset></frameset>"#),
            false,
        ),
        (
            format!(r#"<input type=text>{link}<frameset></frameset>"#),
            true,
        ),
        (
            format!(r#"<head>{link}</head><input type=hidden><frameset></frameset>"#),
            true,
        ),
        (
            format!(r#"<template></template><frameset></frameset>{link}"#),
            false,
        ),
        (
            format!(
                r#"<svg><foreignObject></br></foreignObject></svg><frameset></frameset>{link}"#
            ),
            true,
        ),
    ] {
        let root = project(&format!(
            r#"<!doctype html>{markup}<div class="gap:8px"></div>"#
        ));
        let lines = cli_build(root.path());
        assert_eq!(
            lines
                .iter()
                .any(|line| line.contains("configured HTML inputs link to the CSS outputs")),
            linked,
            "{markup}: {lines:?}"
        );
    }
}

#[test]
fn stylesheet_links_follow_the_foreign_ancestor_scope() {
    let nested = "<g><x>".repeat(20);
    let indexed = format!("<svg><outer>{nested}<foreignObject></absent></outer><div></div>");
    let barrier =
        format!("<svg><foreignObject><div><svg>{nested}</absent></foreignObject></svg></div>");
    for (markup, linked) in [
        ("<svg><foreignObject></svg>", true),
        ("<svg><g><foreignObject></G><div></div>", true),
        ("<math><mrow><mtext></MROW><div></div>", true),
        ("<svg><g><g><foreignObject></g><foreignObject>", false),
        (
            "<svg><foreignObject><div><svg><g></foreignObject></svg></div>",
            false,
        ),
        (indexed.as_str(), true),
        (barrier.as_str(), false),
    ] {
        let root = project(&format!(
            r#"<!doctype html>{markup}<![CDATA[ ]><link rel=stylesheet href=dist/main.css>]]><div class="gap:8px"></div>"#
        ));
        let lines = cli_build(root.path());
        assert_eq!(
            lines
                .iter()
                .any(|line| line.contains("configured HTML inputs link to the CSS outputs")),
            linked,
            "{markup}: {lines:?}"
        );
    }
}

#[test]
fn frameset_distinguishes_cdata_from_html_character_references() {
    for (foreign_text, linked) in [
        ("<![CDATA[&Tab;]]>", true),
        ("<![CDATA[&#9;]]>", true),
        ("<![CDATA[ \t\n]]>", false),
        ("&Tab;&#9;", false),
    ] {
        let root = project(&format!(
            r#"<!doctype html><svg>{foreign_text}</svg><frameset></frameset><link rel=stylesheet href=dist/main.css><p class="gap:8px"></p>"#
        ));
        let lines = cli_build(root.path());
        assert_eq!(
            lines
                .iter()
                .any(|line| line.contains("configured HTML inputs link to the CSS outputs")),
            linked,
            "{foreign_text:?}: {lines:?}"
        );
    }
}

#[test]
fn malformed_literal_attribute_names_do_not_consume_following_attributes() {
    for (source, linked) in [
        ("<link = rel=stylesheet href=dist/main.css>", true),
        ("<link rel=stylesheet /= href=dist/main.css>", true),
        ("<link rel=stylesheet =href=dist/main.css>", false),
        (
            "<link href=wrong.css = rel=stylesheet href=dist/main.css>",
            false,
        ),
        (
            "<input = type=hidden><link rel=stylesheet href=dist/main.css><frameset></frameset>",
            false,
        ),
    ] {
        let root = project(&format!(
            r#"<!doctype html>{source}<p class="gap:8px"></p>"#
        ));
        let lines = cli_build(root.path());
        assert_eq!(
            lines
                .iter()
                .any(|line| line.contains("configured HTML inputs link to the CSS outputs")),
            linked,
            "{source}: {lines:?}"
        );
    }
}

#[test]
fn html_scope_reprocesses_foreign_end_tags_without_crossing_barriers() {
    let link = "<link rel=stylesheet href=dist/main.css>";
    let cdata = format!("<![CDATA[ ]>{link}]]>");
    for (markup, linked) in [
        (format!("<div><svg><g></div>{link}"), true),
        (
            format!("<svg><foreignObject><div><svg><g></div>{link}"),
            true,
        ),
        (
            format!("<svg><foreignObject><div><math><mtext><mglyph></div>{link}"),
            false,
        ),
        (
            format!("<svg><foreignObject><p><button><div></div></button>{cdata}"),
            true,
        ),
        (format!("<svg><foreignObject><li><li></li>{cdata}"), false),
        (format!("<math><mtext><dt><dd></dd>{cdata}"), false),
        (
            format!("<svg><foreignObject><option><option></option>{cdata}"),
            false,
        ),
        (format!("<template><svg><g></template>{link}"), true),
        (format!("<form><svg><g></form>{link}"), false),
        (
            format!(
                "{}{}{}",
                "<template>".repeat(20_000),
                "</template>".repeat(19_999),
                link
            ),
            false,
        ),
        (
            format!(
                "{}{}{}",
                "<template>".repeat(20_000),
                "</template>".repeat(20_000),
                link
            ),
            true,
        ),
    ] {
        let root = project(&format!(
            r#"<!doctype html>{markup}<p class="gap:8px"></p>"#
        ));
        let lines = cli_build(root.path());
        assert_eq!(
            lines
                .iter()
                .any(|line| line.contains("configured HTML inputs link to the CSS outputs")),
            linked,
            "{}: {lines:?}",
            &markup[..markup.len().min(180)]
        );
    }
}

#[test]
fn ordinary_html_end_tags_stop_at_special_elements_after_foreign_content() {
    let link = "<link rel=stylesheet href=dist/main.css>";
    for (outer, inner, linked) in [
        ("span", "div", true),
        ("x-thing", "div", true),
        ("span", "button", true),
        ("div", "span", false),
    ] {
        let source = format!(
            r#"<!doctype html><body><svg><foreignObject><{outer}><{inner}><math><mrow></{outer}></math><![CDATA[ ]>{link}<style>color:blue</style>]]><p class="gap:8px"></p>"#
        );
        let root = project(&source);
        let lines = cli_build(root.path());
        assert_eq!(
            lines
                .iter()
                .any(|line| line.contains("configured HTML inputs link to the CSS outputs")),
            linked,
            "{source}: {lines:?}"
        );
    }
}

// A project with one output file and no matched input writes an empty file and names the cause.
#[test]
fn a_single_output_project_without_inputs_names_the_cause() {
    for inputs in [serde_json::json!([]), serde_json::json!(["missing/*.html"])] {
        let root = project("<div class=\"display:flex\"></div>");
        fs::write(
            root.path().join("grimoire/config/grimoire.config.json"),
            serde_json::to_vec(&serde_json::json!({
                "projects": [{"projectName":"main", "inputPaths": inputs, "output":"dist/styles.css"}]
            }))
            .unwrap(),
        )
        .unwrap();
        let lines = cli_build(root.path());
        assert!(
            lines.iter().any(|l| l
                .contains("Project 'main': no file matches its inputPaths, so its CSS is empty.")
                && l.contains("grimoire/config/grimoire.config.json")),
            "{inputs}: {lines:?}"
        );
        assert!(
            !lines.iter().any(|l| l.starts_with("- Checked")),
            "{lines:?}"
        );
    }
}

// Parts of a value after a spell, split by real spaces, get a warning with the joined spell.
#[test]
fn value_parts_after_a_spell_are_reported_with_the_joined_spell() {
    let root = project(
        "<h3 class=\"font-weight:600 margin:0 0 8px\"></h3>\n<p class=\"margin:0 -8px color:red\"></p>\n<i class=\"border:1px #e5e7eb\"></i>",
    );
    let lines = cli_build(root.path());
    for (place, fix) in [
        ("index.html:1:", "margin:0_0_8px"),
        ("index.html:2:", "margin:0_-8px"),
        ("index.html:3:", "border:1px_#e5e7eb"),
    ] {
        assert!(
            lines.iter().any(|l| l.contains(place)
                && l.contains(fix)
                && l.contains("a space separates spells")),
            "{place} {fix}: {lines:?}"
        );
    }
    // The warning does not change the CSS: the spell before the parts still builds.
    let css = fs::read_to_string(root.path().join("dist/main.css")).unwrap();
    assert!(css.contains("margin:0"), "{css}");
}

// Ordinary classes next to spells are not value parts.
#[test]
fn ordinary_classes_after_a_spell_are_not_value_parts() {
    let root = project(
        "<div class=\"display:flex card btn-primary md:flex gap:8px solid auto\"></div>\n<p class=\"card 12 color:red\"></p>",
    );
    let summary = build(root.path()).unwrap();
    assert!(summary.spell_warnings.is_empty(), "{summary:?}");
}

#[test]
fn split_selector_warning_preserves_the_mobile_area_and_compiles_when_applied() {
    let root = project(concat!(
        "<html class=\"(max-width:767px)__{_ [data-testid=menu-button]}display:block ",
        "{.panel\t[data-open]}color:red\">\n",
        "<button class=\"(max-width:767px)__{[aria-expanded=true]}display:none card\"></button>",
        "</html>"
    ));
    let output = root.path().join("dist/main.css");
    let lines = cli_build(root.path());
    let warnings: Vec<_> = lines
        .iter()
        .filter(|line| line.contains("A space inside the selector"))
        .collect();
    assert_eq!(warnings.len(), 2, "{lines:?}");
    for (warning, correction) in warnings.into_iter().zip([
        "(max-width:767px)__{_[data-testid=menu-button]}display:block",
        "{.panel_[data-open]}color:red",
    ]) {
        assert!(warning.contains("index.html:1:"), "{warning}");
        assert!(
            warning.ends_with(&format!("Correct: {correction}")),
            "{warning}"
        );
    }
    let css = fs::read_to_string(&output).unwrap();
    assert!(!css.contains("display:block"), "{css}");

    let source = root.path().join("index.html");
    let html = fs::read_to_string(&source)
        .unwrap()
        .replace("{_ [data-testid", "{_[data-testid")
        .replace("{.panel\t[data-open]", "{.panel_[data-open]");
    fs::write(source, html).unwrap();
    let lines = cli_build(root.path());
    assert!(
        !lines
            .iter()
            .any(|line| line.contains("A space inside the selector"))
    );
    let css = fs::read_to_string(output).unwrap();
    assert!(css.contains("@media") && css.contains("767px"), "{css}");
    assert!(
        css.contains(" [data-testid") && css.contains("display:block"),
        "{css}"
    );
    assert!(
        css.contains(".panel [data-open]") && css.contains("color:red"),
        "{css}"
    );
}

// A scroll activation is one input token even when it expands to many rules.
#[test]
fn build_distinguishes_scroll_activations_from_standalone_spells() {
    let root = project(
        r#"<head><link rel="stylesheet" href="dist/main.css"></head><main class="panel opacity:.8"></main>"#,
    );
    fs::write(
        root.path().join("grimoire/config/grimoire.config.json"),
        serde_json::to_vec(&serde_json::json!({
            "projects": [{"inputPaths":["index.html"], "output":"dist/main.css"}],
            "scrolls": [{"name":"panel", "spells":["display:grid", "gap:8px", "md__gap:12px"]}]
        }))
        .unwrap(),
    )
    .unwrap();

    let lines = cli_build(root.path());
    let css = fs::read_to_string(root.path().join("dist/main.css")).unwrap();
    assert!(css.contains(".panel{display:grid;}"), "{css}");
    assert!(css.contains(".panel{gap:8px;}"), "{css}");
    assert_eq!(
        lines[0],
        format!(
            "- Wrote dist/main.css: 1 scroll activation(s), 1 standalone spell(s), {} CSS bytes; @media from 768px.",
            css.len()
        ),
    );
}

#[test]
fn build_warns_when_the_class_quote_precedes_a_media_spell() {
    let token = "(width>=600px)__color:#123456";
    let malformed = format!("<p\n class='font-size:20px' {token} id='notice'>Text</p>");
    let root = project(&malformed);
    let summary = build(root.path()).unwrap();
    let [warning] = summary.spell_warnings.as_slice() else {
        panic!("{summary:?}");
    };
    assert!(warning.path.ends_with("index.html"));
    assert_eq!((warning.line, warning.column), (2, 25));
    assert_eq!(warning.token, token);
    assert!(
        warning
            .message
            .contains("Move the closing quote after the spell.")
    );

    let output = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root.path())
        .arg("build")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("warning: index.html:2:25:"), "{stdout}");

    let css_path = root.path().join("dist/main.css");
    let malformed_css = fs::read(&css_path).unwrap();
    assert!(String::from_utf8_lossy(&malformed_css).contains("@media"));
    let repaired = format!("<p\n class='font-size:20px {token}' id='notice'>Text</p>");
    fs::write(root.path().join("index.html"), repaired).unwrap();
    assert!(build(root.path()).unwrap().spell_warnings.is_empty());
    assert_eq!(fs::read(css_path).unwrap(), malformed_css);
}

#[test]
fn detached_media_warning_requires_a_quoted_class_in_an_html_start_tag() {
    let token = "(width>=600px)__color:#123456";
    for html in [
        format!("<p class=font-size:20px {token}>Text</p>"),
        format!("<p title='font-size:20px' {token}>Text</p>"),
        format!("<p class='font-size:20px'>\n {token}</p>"),
        format!("<p title=\"class='font-size:20px' {token}\">Text</p>"),
        format!("<script>const fixture = `<p class='font-size:20px' {token}>`;</script>"),
        "<p class='font-size:20px' data-note='reading > 5'>Text</p>".into(),
    ] {
        let root = project(&html);
        let summary = build(root.path()).unwrap();
        assert!(summary.spell_warnings.is_empty(), "{html}: {summary:?}");
    }

    let root = project("");
    fs::write(
        root.path().join("index.js"),
        format!("<p class='font-size:20px' {token} id='notice'>Text</p>"),
    )
    .unwrap();
    let config = root.path().join("grimoire/config/grimoire.config.json");
    let source = fs::read_to_string(&config).unwrap();
    fs::write(&config, source.replace("index.html", "index.js")).unwrap();
    let summary = build(root.path()).unwrap();
    assert!(summary.spell_warnings.is_empty(), "{summary:?}");
}
