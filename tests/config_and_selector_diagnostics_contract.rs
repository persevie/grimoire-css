//! Diagnostics for invalid configuration, selectors and spell values.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn project() -> Value {
    json!({"projectName": "main", "inputPaths": ["index.html"], "output":"dist/styles.css"})
}

/// Runs the CLI build on one page; returns success and the combined output.
fn cli_build(config: Value, classes: &str) -> (bool, String) {
    cli_build_in(tempdir().unwrap().path(), config, classes)
}

fn cli_build_in(root: &Path, config: Value, classes: &str) -> (bool, String) {
    let config_path = root.join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    fs::write(
        root.join("index.html"),
        format!("<div class=\"{classes}\"></div>"),
    )
    .unwrap();
    let mut config = config;
    config["optimize"] = json!(true);
    fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root)
        .arg("build")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output.status.success(), text)
}

#[test]
fn shared_entry_that_writes_the_project_output_names_both_entries() {
    let (ok, out) = cli_build(
        json!({"projects": [project()], "shared": [{"output": "dist/styles.css", "reset": true}]}),
        "display:flex",
    );
    assert!(!ok, "{out}");
    assert!(out.contains("output_conflict"), "{out}");
    assert!(
        out.contains("Two config entries write this file: projects[0] and shared[0].")
            || out.contains("Two config entries write this file: shared[0] and projects[0]."),
        "{out}"
    );
    assert!(
        out.contains("help: Give each entry its own output file."),
        "{out}"
    );
}

#[test]
fn shared_entry_with_its_own_output_builds() {
    let (ok, out) = cli_build(
        json!({"projects": [project()], "shared": [{"output": "dist/theme.css", "reset": true}]}),
        "display:flex",
    );
    assert!(ok, "{out}");
}

#[test]
fn misplaced_config_keys_name_where_they_belong() {
    let mut nested = project();
    nested["scrolls"] = json!([{"name": "chip", "spells": ["padding:4px"]}]);
    for (config, expected) in [
        (
            json!({"projects": [nested]}),
            "'scrolls' is a top-level key, but it is in projects[0]. Move it next to \"projects\".",
        ),
        (
            json!({"projects": [project()], "inputPaths": ["a.html"]}),
            "'inputPaths' is a project key, but it is at the top level. Put it in a \"projects\" entry.",
        ),
        (
            json!({"projects": [project()], "cssVariables": {}}),
            "'cssVariables' is a shared or critical key, but it is at the top level. Put it in a \"shared\" or \"critical\" entry.",
        ),
    ] {
        let (ok, out) = cli_build(config, "display:flex");
        assert!(!ok, "{out}");
        assert!(out.contains(expected), "{out}");
    }
}

#[test]
fn unknown_config_keys_keep_the_parser_message() {
    let (ok, out) = cli_build(
        json!({"projects": [project()], "colours": {}}),
        "display:flex",
    );
    assert!(!ok, "{out}");
    assert!(out.contains("unknown field `colours`"), "{out}");
}

#[test]
fn joined_spells_with_a_focus_inside_get_the_joined_spell_error() {
    let (ok, out) = cli_build(
        json!({"projects": [project()]}),
        "position:relative_width:200px_{:hover_>_.overlay}opacity:1",
    );
    assert!(!ok, "{out}");
    assert!(
        out.contains("The value of 'position' contains another spell, 'width:200px'"),
        "{out}"
    );
    assert!(!out.contains("not static"), "{out}");
}

#[test]
fn class_name_joined_with_a_spell_gets_a_space_hint() {
    let (ok, out) = cli_build(
        json!({"projects": [project()]}),
        "overlay_position:absolute",
    );
    assert!(!ok, "{out}");
    assert!(
        out.contains(
            "'overlay_position' joins the class 'overlay' and the spell 'position:absolute'."
        ),
        "{out}"
    );
    assert!(
        out.contains("Correct: class=\"overlay position:absolute\""),
        "{out}"
    );
}

#[test]
fn scroll_without_arguments_called_with_one_gets_the_name_only_form() {
    let config = json!({"projects": [project()], "scrolls": [{"name": "button", "spells": ["padding:4px"]}]});
    let (ok, out) = cli_build(config.clone(), "button:base");
    assert!(!ok, "{out}");
    assert!(
        out.contains("This scroll has no '$'. Write only its name: class=\"button\""),
        "{out}"
    );
    let (ok, out) = cli_build(config, "button");
    assert!(ok, "{out}");
}

#[test]
fn error_report_matches_the_cli_text_with_source_and_help() {
    let root = tempdir().unwrap();
    let config_path = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    fs::write(
        root.path().join("index.html"),
        "<div class=\"display:flex_gap:8px\"></div>",
    )
    .unwrap();
    let mut config = json!({"projects": [project()]});
    config["optimize"] = json!(true);
    fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    let report = grimoire_css_lib::build(root.path()).unwrap_err().report();
    for part in [
        "grimoire_css::invalid_spell_format",
        "contains another spell, 'gap:8px'",
        "index.html:1:13",
        "help: Put a space between spells.",
    ] {
        assert!(report.contains(part), "{part}: {report}");
    }
    let (_, cli) = cli_build(json!({"projects": [project()]}), "display:flex_gap:8px");
    let excerpt = |text: &str| {
        text[text.find("contains another spell").unwrap()..]
            .lines()
            .next()
            .unwrap()
            .to_owned()
    };
    assert_eq!(excerpt(&report), excerpt(&cli));
}

// `cssVariables` maps selectors to variables; an `@media` key holds a selector map.
#[test]
fn css_variables_map_selectors_and_media_queries_to_variables() {
    let root = tempdir().unwrap();
    let config_path = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    fs::write(
        root.path().join("index.html"),
        "<div class=\"color:var(--text)\"></div>",
    )
    .unwrap();
    // Raw JSON keeps the key order, which `json!` would sort.
    let config = format!(
        r##"{{"optimize": true, "projects": [{}], "shared": [{{"output": "dist/theme.css", "cssVariables": {{
            ":root": {{"text": "#1f2937"}},
            "[data-theme=dark]": {{"--text": "#e6e8eb"}},
            "@media (prefers-color-scheme: dark)": {{":root": {{"text": "#f9fafb"}}}}
        }}}}]}}"##,
        project()
    );
    fs::write(&config_path, config).unwrap();
    grimoire_css_lib::build(root.path()).unwrap();
    let css = fs::read_to_string(root.path().join("dist/theme.css")).unwrap();
    let light = css.find(":root{--text:#1f2937}").expect(&css);
    let dark = css.find("[data-theme=dark]{--text:#e6e8eb}").expect(&css);
    let media = css
        .find("@media (prefers-color-scheme:dark){:root{--text:#f9fafb}}")
        .expect(&css);
    // Key order is CSS order: a later rule wins over an earlier one of equal specificity.
    assert!(light < dark && dark < media, "{css}");
}

#[test]
fn css_variables_of_the_wrong_shape_are_rejected_with_an_example() {
    for (variables, expected) in [
        (
            json!({":root": {"[data-theme=dark]": {"text": "#000"}}}),
            "\":root\" is a selector, so its value is variables",
        ),
        (
            json!({"@media (prefers-color-scheme: dark)": {"text": "#000"}}),
            "is an at-rule, so its value is selectors with variables",
        ),
    ] {
        let (ok, out) = cli_build(
            json!({"projects": [project()], "shared": [{"output": "dist/theme.css", "cssVariables": variables}]}),
            "display:flex",
        );
        assert!(!ok, "{out}");
        assert!(out.contains(expected), "{out}");
    }
}

#[test]
fn a_pseudo_element_after_one_colon_gets_a_warning_with_the_form() {
    for (classes, name, fixed) in [
        (
            "{:placeholder}color:#9ca3af",
            "placeholder",
            "{::placeholder}color:#9ca3af",
        ),
        (
            "{:selection}color:pink",
            "selection",
            "{::selection}color:pink",
        ),
    ] {
        let (ok, out) = cli_build(json!({"projects": [project()]}), classes);
        assert!(ok, "{classes}: {out}");
        assert!(
            out.contains(&format!(
                "'{name}' is a pseudo-element, so ':{name}' matches nothing. Write {fixed}."
            )),
            "{classes}: {out}"
        );
    }
}

#[test]
fn the_focus_form_of_a_pseudo_element_builds() {
    let root = tempdir().unwrap();
    let (ok, out) = cli_build_in(
        root.path(),
        json!({"projects": [project()]}),
        "{::placeholder}color:#9ca3af {:hover::selection}color:pink",
    );
    assert!(ok, "{out}");
    let css = fs::read_to_string(root.path().join("dist/styles.css")).unwrap();
    assert!(css.contains("::placeholder{color:#9ca3af}"), "{css}");
    assert!(css.contains(":hover::selection{color:pink}"), "{css}");
}

#[test]
fn css2_pseudo_elements_and_plain_classes_keep_the_effect_form() {
    // Browsers accept ':before', ':after', ':first-line' and ':first-letter'.
    let root = tempdir().unwrap();
    let (ok, out) = cli_build_in(
        root.path(),
        json!({"projects": [project()]}),
        "{::before}content:'x' {::first-letter}color:red placeholder:shown",
    );
    assert!(ok, "{out}");
    let css = fs::read_to_string(root.path().join("dist/styles.css")).unwrap();
    assert!(css.contains(":before{content:\"x\"}"), "{css}");
    assert!(css.contains(":first-letter{color:red}"), "{css}");
}

#[test]
fn an_area_written_as_a_pseudo_class_gets_a_warning_with_the_form() {
    let (ok, out) = cli_build(
        json!({"projects": [project()]}),
        "{:md}grid-template-columns:repeat(2,_1fr)",
    );
    assert!(ok, "{out}");
    assert!(
        out.contains(
            "'md' is an area, not a pseudo-class, so the selector matches nothing. Write md__grid-template-columns:repeat(2,_1fr)."
        ),
        "{out}"
    );
}

#[test]
fn an_unknown_pseudo_class_gets_a_warning_and_the_css() {
    let root = tempdir().unwrap();
    let (ok, out) = cli_build_in(
        root.path(),
        json!({"projects": [project()]}),
        "{:hoverr}color:red",
    );
    assert!(ok, "{out}");
    assert!(
        out.contains("':hoverr' is not a CSS pseudo-class that the build knows."),
        "{out}"
    );
    let css = fs::read_to_string(root.path().join("dist/styles.css")).unwrap();
    assert!(css.contains(":hoverr{color:red}"), "{css}");
}

#[test]
fn selector_text_before_a_property_gets_a_warning_with_a_form_that_builds() {
    // An attribute selector needs no leading colon inside the suggested clause.
    for (classes, fixed) in [
        (
            "[aria-current=page]:color:#1b2236",
            "{[aria-current=page]}color:#1b2236",
        ),
        (
            "[::-webkit-details-marker]:display:none",
            "{::-webkit-details-marker}display:none",
        ),
        (
            "md__[data-featured]:border:2px_solid_#3b5bdb",
            "md__{[data-featured]}border:2px_solid_#3b5bdb",
        ),
    ] {
        let (ok, out) = cli_build(json!({"projects": [project()]}), classes);
        assert!(ok, "{out}");
        assert!(out.contains(&format!("Write {fixed}.")), "{classes}: {out}");
        let (ok, out) = cli_build(json!({"projects": [project()]}), fixed);
        assert!(ok, "{fixed}: {out}");
    }
}

#[test]
fn a_dark_pseudo_class_points_to_theme_variables() {
    let (ok, out) = cli_build(json!({"projects": [project()]}), "{:dark}background:#000");
    assert!(ok, "{out}");
    assert!(out.contains("':dark' is not a CSS pseudo-class"), "{out}");
    assert!(out.contains("use var(--name) in the spell"), "{out}");
}

#[test]
fn standard_and_vendor_pseudo_classes_keep_the_effect_form() {
    let root = tempdir().unwrap();
    let (ok, out) = cli_build_in(
        root.path(),
        json!({"projects": [project()]}),
        "{:hover:focus-visible}color:red {:nth-child(2n+1)}color:blue {:has(>_img)}display:grid \
{:-webkit-autofill}color:green {:user-invalid}color:red md__{:hover}color:pink {:hoverr}color:gray",
    );
    assert!(ok, "{out}");
    let css = fs::read_to_string(root.path().join("dist/styles.css")).unwrap();
    assert!(css.contains(":hover:focus-visible{color:red}"), "{css}");
    assert!(
        css.contains(":nth-child(odd){color:#00f}") || css.contains(":nth-child(2n+1){color:#00f}"),
        "{css}"
    );
    assert!(css.contains(":-webkit-autofill{color:green}"), "{css}");
}
