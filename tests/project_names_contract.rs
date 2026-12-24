//! Resolve project-defined areas and clauses in disk and memory builds.

use grimoire_css_lib::{
    BuildSession, Cancellation, Change, ChangeSet, MemorySettings, SessionOptions, build_in_memory,
    config::{ConfigInMemory, ConfigInMemoryEntry, ProjectNames},
};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command, process::Output};
use tempfile::{TempDir, tempdir};

fn names() -> Value {
    json!({
        "areas": {
            "tablet": "(width>=900px)",
            "motion-ok": "(prefers-reduced-motion:no-preference)"
        },
        "clauses": {
            "dark": "[data-theme=dark]_&",
            "group-hover": ".group:hover_&",
            "peer-checked": ".peer:checked_~_&",
            "interactive": ":hover,:focus-visible"
        }
    })
}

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

/// The stylesheet and the build text of a project that must build.
fn built(classes: &[&str], extra: Value) -> (String, String) {
    let root = project(classes, extra);
    let output = cli(root.path(), &["build"]);
    assert!(output.status.success(), "{classes:?}: {}", text(&output));
    (
        fs::read_to_string(root.path().join("dist/styles.css")).unwrap(),
        text(&output),
    )
}

fn build_error(class: &str, extra: Value) -> String {
    let root = project(&[class], extra);
    let output = cli(root.path(), &["build"]);
    assert!(!output.status.success(), "{class} must stop the build");
    assert!(
        !root.path().join("dist/styles.css").exists(),
        "a stopped build writes no CSS"
    );
    text(&output)
}

fn config_error(key: &str, name: &str, value: &str) -> String {
    build_error("color:red", json!({key: {name: value}}))
}

#[test]
fn an_area_name_gives_its_value_and_keeps_the_written_class() {
    let (css, _) = built(&["tablet__gap:8px"], names());
    assert_eq!(
        css,
        "@media (width>=900px){.tablet\\_\\_gap\\:8px{gap:8px;}}"
    );

    let (css, _) = built(&["tablet__@supports_(display:grid)__gap:8px"], names());
    assert_eq!(
        css,
        "@media (width>=900px){@supports (display:grid){.tablet\\_\\_\\@supports\\_\\(display\\:grid\\)\\_\\_gap\\:8px{gap:8px;}}}"
    );

    let (css, _) = built(&["motion-ok__{:hover}transform:scale(1.05)"], names());
    assert_eq!(
        css,
        "@media (prefers-reduced-motion:no-preference){.motion-ok\\_\\_\\{\\:hover\\}transform\\:scale\\(1\\.05\\):hover{transform:scale(1.05);}}"
    );

    let (css, _) = built(&["tablet__color:navy;opacity:0.8"], names());
    let class = ".tablet\\_\\_color\\:navy\\;opacity\\:0\\.8";
    assert_eq!(
        css,
        format!("@media (width>=900px){{{class}{{color:navy;}}{class}{{opacity:0.8;}}}}")
    );
}

#[test]
fn an_area_name_works_with_a_scroll_and_inside_a_scroll() {
    let mut extra = names();
    extra["scrolls"] = json!([
        {"name": "card", "spells": ["padding:8px", "tablet__padding:16px"]}
    ]);
    let (css, _) = built(&["card"], extra.clone());
    assert_eq!(
        css,
        ".card{padding:8px;}@media (width>=900px){.card{padding:16px;}}"
    );
    let (css, _) = built(&["motion-ok__card"], extra);
    assert!(
        css.starts_with(
            "@media (prefers-reduced-motion:no-preference){.motion-ok\\_\\_card{padding:8px;}"
        ),
        "{css}"
    );
    assert!(
        css.contains("@media (width>=900px){.motion-ok\\_\\_card{padding:16px;}}"),
        "{css}"
    );
}

#[test]
fn the_order_of_rules_follows_the_value_of_the_area() {
    // 640 < 900 < 1024, and the name has the position of its written value.
    let (css, _) = built(
        &["lg__gap:5px tablet__gap:2px gap:1px sm__gap:4px (width>=900px)__gap:3px"],
        names(),
    );
    let at = |rule: &str| css.find(rule).unwrap_or_else(|| panic!("{rule} in {css}"));
    assert!(at("{gap:1px;}") < at("{gap:4px;}"), "{css}");
    assert!(at("{gap:4px;}") < at("{gap:2px;}"), "{css}");
    assert!(at("{gap:4px;}") < at("{gap:3px;}"), "{css}");
    assert!(at("{gap:2px;}") < at("{gap:5px;}"), "{css}");
    assert!(at("{gap:3px;}") < at("{gap:5px;}"), "{css}");

    let (reordered, _) = built(
        &["(width>=900px)__gap:3px sm__gap:4px gap:1px tablet__gap:2px lg__gap:5px"],
        names(),
    );
    assert_eq!(css, reordered, "the order of classes has no effect");
}

#[test]
fn a_project_replaces_the_value_of_a_built_in_area() {
    let extra = json!({
        "areas": {"md": "(width>=800px)"},
        "scrolls": [{"name": "wide", "spells": ["md__gap:2px"]}]
    });
    let (css, _) = built(&["md__gap:1px lg__gap:3px wide"], extra);
    assert!(
        css.contains("@media (width>=800px){.md\\_\\_gap\\:1px{gap:1px;}}"),
        "{css}"
    );
    assert!(
        css.contains("@media (width>=800px){.wide{gap:2px;}}"),
        "{css}"
    );
    assert!(
        css.contains("@media (min-width: 1024px){.lg\\_\\_gap\\:3px{gap:3px;}}"),
        "another built-in area keeps its width: {css}"
    );
    assert!(!css.contains("768px"), "{css}");
}

#[test]
fn a_clause_name_gives_its_value_and_the_text_after_the_name() {
    let (css, _) = built(&["{$dark}color:white"], names());
    assert_eq!(
        css,
        "[data-theme=dark] .\\{\\$dark\\}color\\:white{color:white;}"
    );

    let (css, _) = built(&["{$dark:hover}color:white"], names());
    assert_eq!(
        css,
        "[data-theme=dark] .\\{\\$dark\\:hover\\}color\\:white:hover{color:white;}"
    );

    let (css, _) = built(&["md__{$group-hover_>_a}color:red"], names());
    assert_eq!(
        css,
        "@media (min-width: 768px){.group:hover .md\\_\\_\\{\\$group-hover\\_\\>\\_a\\}color\\:red > a{color:red;}}"
    );

    let (css, _) = built(&["{$peer-checked}display:block"], names());
    assert_eq!(
        css,
        ".peer:checked ~ .\\{\\$peer-checked\\}display\\:block{display:block;}"
    );

    // A value that is a list, without text after the name.
    let (css, _) = built(&["{$interactive}color:red"], names());
    assert_eq!(
        css,
        ".\\{\\$interactive\\}color\\:red:hover,.\\{\\$interactive\\}color\\:red:focus-visible{color:red;}"
    );

    // An area name and a clause name in one spell with several properties.
    let (css, _) = built(&["tablet__{$dark}color:white;opacity:0.9"], names());
    let class = "[data-theme=dark] .tablet\\_\\_\\{\\$dark\\}color\\:white\\;opacity\\:0\\.9";
    assert_eq!(
        css,
        format!("@media (width>=900px){{{class}{{color:white;}}{class}{{opacity:0.9;}}}}")
    );
}

#[test]
fn a_clause_name_works_with_a_scroll_and_inside_a_scroll() {
    let mut extra = names();
    extra["scrolls"] = json!([
        {"name": "panel", "spells": ["color:black", "{$dark}color:white"]}
    ]);
    let (css, _) = built(&["panel"], extra.clone());
    assert_eq!(
        css,
        ".panel{color:black;}[data-theme=dark] .panel{color:white;}"
    );
    let (css, _) = built(&["{$group-hover}panel"], extra);
    assert!(
        css.contains(".group:hover .\\{\\$group-hover\\}panel{color:black;}"),
        "{css}"
    );
}

#[test]
fn a_wrong_clause_name_stops_the_build() {
    // One edit away, another name, and a project without the key.
    let error = build_error("{$drk}color:white", names());
    assert!(error.contains("Unknown clause name '$drk'"), "{error}");
    assert!(error.contains("Did you mean $dark?"), "{error}");

    let error = build_error("{$sidebar-open}color:white", names());
    assert!(
        error.contains("Unknown clause name '$sidebar-open'"),
        "{error}"
    );
    assert!(error.contains("$dark"), "{error}");
    assert!(error.contains("grimoire_css list clauses"), "{error}");

    // Match the entire name so `dark` cannot capture a longer identifier.
    let error = build_error("{$dark-mode}color:white", names());
    assert!(
        error.contains("Unknown clause name '$dark-mode'"),
        "{error}"
    );

    let error = build_error("{$dark}color:white", json!({}));
    assert!(error.contains("Unknown clause name '$dark'"), "{error}");
    assert!(error.contains("\"clauses\""), "{error}");
    assert!(!error.contains("Unexpected token"), "{error}");
}

#[test]
fn a_clause_name_has_rules_for_its_place_and_for_a_list() {
    let error = build_error("{$interactive_>_a}color:red", names());
    assert!(error.contains("is a list"), "{error}");
    assert!(error.contains("'$interactive'"), "{error}");

    let error = build_error("{:hover,$dark}color:red", names());
    assert!(
        error.contains("allowed only at the start of a clause"),
        "{error}"
    );

    // The error shows what the name stands for and builds no correction from the value.
    let error = build_error("{$dark,a}color:red", names());
    assert!(error.contains("starts with a name"), "{error}");
    assert!(
        error.contains("'{$dark,a}' is '{[data-theme=dark]_&,a}'"),
        "{error}"
    );
    assert!(!error.contains("Correct:"), "{error}");
}

#[test]
fn the_config_rejects_wrong_names_and_values() {
    for name in ["Tablet", "-wide", "a_b", ""] {
        let error = config_error("areas", name, "(width>=900px)");
        assert!(
            error.contains(&format!("\"areas.{name}\"")),
            "{name}: {error}"
        );
        assert!(error.contains("an area name has"), "{name}: {error}");
    }
    for name in ["print", "and", "not", "screen", "all"] {
        let error = config_error("areas", name, "(width>=900px)");
        assert!(
            error.contains("is a word of CSS media queries"),
            "{name}: {error}"
        );
    }
    let error = config_error("areas", "tablet", "");
    assert!(error.contains("the value is empty"), "{error}");
    let error = config_error("areas", "tablet", "(width >= 900px)");
    assert!(error.contains("Write '_' for a space"), "{error}");
    let error = config_error("areas", "tablet", "md__(orientation:landscape)");
    assert!(error.contains("has the area name 'md'"), "{error}");
    let error = config_error("areas", "tablet", "wide");
    assert!(error.contains("\"areas.tablet\""), "{error}");
    assert!(error.contains("is not an area"), "{error}");
    // The CSS parser of the build decides what valid CSS is.
    let error = config_error("areas", "tablet", "@supports_x");
    assert!(error.contains("\"areas.tablet\""), "{error}");
    assert!(error.contains("does not make valid CSS"), "{error}");
    for name in ["Dark", "2x", "a_b"] {
        let error = config_error("clauses", name, ":hover");
        assert!(error.contains("a clause name has"), "{name}: {error}");
    }
    let error = config_error("clauses", "dark", "$other_&");
    assert!(error.contains("the value has '$'"), "{error}");
    let error = config_error("clauses", "dark", "{:hover}");
    assert!(error.contains("\"clauses.dark\""), "{error}");
    let error = config_error("clauses", "dark", "a");
    assert!(error.contains("\"clauses.dark\""), "{error}");
    assert!(error.contains("starts with a name"), "{error}");
    let error = config_error("clauses", "dark", ":not()");
    assert!(error.contains("\"clauses.dark\""), "{error}");
    assert!(error.contains("does not make valid CSS"), "{error}");
}

#[test]
fn the_area_warning_lists_the_areas_of_the_project() {
    let (css, message) = built(&["tablt__gap:8px"], names());
    assert_eq!(css, "");
    assert!(
        message.contains("'tablt' is not an area")
            && message.contains("an area of the project (motion-ok, tablet)"),
        "{message}"
    );
    // The advice about an area after a clause knows the areas of the project.
    let (_, message) = built(&["{_a}tablet__color:red"], names());
    assert!(
        message.contains("Write tablet__{_a}color:red."),
        "{message}"
    );
    // Without the key the text does not change.
    let (_, message) = built(&["tablet__gap:8px"], json!({}));
    assert!(
        message.contains(
            "Use a built-in area (sm, md, lg, xl, 2xl), a media query in parentheses or an at-rule."
        ),
        "{message}"
    );
}

#[test]
#[cfg(feature = "analyzer")]
fn the_tools_know_the_names() {
    let root = project(&["tablet__{$dark}color:white", "{$dark}padding:12"], {
        let mut extra = names();
        extra["areas"]["md"] = json!("(width>=800px)");
        extra
    });
    let areas: Value =
        serde_json::from_slice(&cli(root.path(), &["list", "areas"]).stdout).unwrap();
    let areas = areas["areas"].as_array().unwrap();
    let find = |name: &str| areas.iter().find(|area| area["name"] == name).unwrap();
    assert_eq!(find("sm")["value"], "(min-width:640px)");
    assert_eq!(find("sm")["source"], "built-in");
    assert_eq!(find("md")["value"], "(width>=800px)");
    assert_eq!(find("md")["source"], "config");
    assert_eq!(find("tablet")["value"], "(width>=900px)");
    assert_eq!(areas.iter().filter(|area| area["name"] == "md").count(), 1);

    let clauses: Value =
        serde_json::from_slice(&cli(root.path(), &["list", "clauses"]).stdout).unwrap();
    assert!(
        clauses["clauses"]
            .as_array()
            .unwrap()
            .contains(&json!({"name": "dark", "value": "[data-theme=dark]_&"})),
        "{clauses}"
    );

    let config: Value = serde_json::from_slice(&cli(root.path(), &["config"]).stdout).unwrap();
    assert!(
        config["areas"]
            .as_array()
            .unwrap()
            .contains(&json!({"name": "tablet", "value": "(width>=900px)"})),
        "{config}"
    );
    assert_eq!(config["clauses"].as_array().unwrap().len(), 4, "{config}");

    let explained = text(&cli(
        root.path(),
        &["explain", "tablet__{$dark}color:white"],
    ));
    assert!(
        explained.contains("@media (width>=900px)") && explained.contains("[data-theme=dark] ."),
        "{explained}"
    );
    let lint: Value = serde_json::from_slice(&cli(root.path(), &["lint"]).stdout).unwrap();
    let errors = lint["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{lint}");
    assert_eq!(errors[0]["code"], "unitless_length");
    assert_eq!(errors[0]["occurrence"]["token"], "{$dark}padding:12");

    // `lint` reports a wrong clause name with the text of the build, as it
    // reports each error that stops the parse of a spell.
    let wrong = project(&["{$drk}color:white"], names());
    let lint: Value = serde_json::from_slice(&cli(wrong.path(), &["lint"]).stdout).unwrap();
    let errors = lint["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{lint}");
    assert_eq!(errors[0]["code"], "parse_error");
    let message = errors[0]["message"].as_str().unwrap();
    assert!(
        message.contains("Unknown clause name '$drk'") && message.contains("Did you mean $dark?"),
        "{message}"
    );
    assert!(
        text(&cli(wrong.path(), &["build", "--dry-run"])).contains("Unknown clause name '$drk'")
    );

    // A project without names has no new keys.
    let plain = project(&["color:red"], json!({}));
    let config: Value = serde_json::from_slice(&cli(plain.path(), &["config"]).stdout).unwrap();
    assert!(
        config.get("areas").is_none() && config.get("clauses").is_none(),
        "{config}"
    );
}

fn memory_names() -> ProjectNames {
    ProjectNames {
        areas: [("tablet".to_string(), "(width>=900px)".to_string())].into(),
        clauses: [("dark".to_string(), "[data-theme=dark]_&".to_string())].into(),
    }
}

fn memory_config(content: &str, names: ProjectNames) -> ConfigInMemory {
    ConfigInMemory {
        css_tokens: Default::default(),
        tokens: Default::default(),
        projects: vec![ConfigInMemoryEntry {
            name: "main".into(),
            content: vec![content.into()],
        }],
        variables: None,
        scrolls: None,
        custom_animations: Default::default(),
        browserslist_content: None,
        names,
    }
}

#[test]
fn a_build_in_memory_takes_the_names_also_outside_a_class_attribute() {
    // A quoted token in a script is a spell. A build in
    // memory writes minified CSS.
    let source = "const a = \"tablet__gap:8px\"; const b = \"{$dark}color:white\";";
    let output = build_in_memory(&memory_config(source, memory_names())).unwrap();
    assert_eq!(
        output[0].content.as_str(),
        "[data-theme=dark] .\\{\\$dark\\}color\\:white{color:#fff}@media (width>=900px){.tablet__gap\\:8px{gap:8px}}"
    );

    let error = build_in_memory(&memory_config(
        "<p class=\"color:red\">",
        ProjectNames {
            areas: [("print".to_string(), "(width>=900px)".to_string())].into(),
            clauses: Default::default(),
        },
    ))
    .unwrap_err();
    assert!(error.to_string().contains("\"areas.print\""), "{error}");
}

#[test]
fn a_session_in_memory_rebuilds_when_the_names_change() {
    let source = "<p class=\"tablet__gap:8px {$dark}color:white\">";
    let cancel = Cancellation::default();
    let mut session = BuildSession::open_in_memory(
        memory_config(source, memory_names()),
        SessionOptions::default(),
    )
    .unwrap();
    let first = session.build(&cancel).unwrap();
    assert!(
        first.compiled_outputs[0]
            .content
            .as_str()
            .contains("@media (width>=900px)"),
        "{}",
        first.compiled_outputs[0].content.as_str()
    );
    let mut changed = memory_names();
    changed
        .areas
        .insert("tablet".into(), "(width>=1000px)".into());
    changed.clauses.insert("dark".into(), ".dark_&".into());
    let second = session
        .apply(
            ChangeSet {
                changes: vec![Change::ConfigChanged(Some(MemorySettings {
                    names: changed,
                    ..Default::default()
                }))],
            },
            &cancel,
        )
        .unwrap();
    assert_eq!(
        second.compiled_outputs[0].content.as_str(),
        ".dark .\\{\\$dark\\}color\\:white{color:#fff}@media (width>=1000px){.tablet__gap\\:8px{gap:8px}}"
    );
}

#[test]
fn a_session_of_files_rebuilds_when_the_names_change() {
    // The names are part of the identity of the settings.
    let root = project(&["tablet__gap:8px"], names());
    let mut session = BuildSession::open(root.path(), SessionOptions::default()).unwrap();
    let cancel = Cancellation::default();
    session.build(&cancel).unwrap();
    let css = root.path().join("dist/styles.css");
    assert!(fs::read_to_string(&css).unwrap().contains("(width>=900px)"));

    let mut config = names();
    config["areas"]["tablet"] = json!("(width>=1000px)");
    config["projects"] = json!([{"inputPaths": ["index.html"], "output": "dist/styles.css"}]);
    fs::write(
        root.path().join("grimoire/config/grimoire.config.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    session
        .apply(
            ChangeSet {
                changes: vec![Change::ConfigChanged(None)],
            },
            &cancel,
        )
        .unwrap();
    assert_eq!(
        fs::read_to_string(&css).unwrap(),
        "@media (width>=1000px){.tablet\\_\\_gap\\:8px{gap:8px;}}"
    );
    session.close();
}

#[test]
fn the_guide_and_the_schema_describe_the_names() {
    // The examples of the guide are the spells that the tests above build
    // with the same config values.
    let root = project(&["color:red"], json!({}));
    let guide = text(&cli(root.path(), &["guide", "config"]));
    for line in [
        "- \"areas\": {\"tablet\": \"(width>=900px)\"}: your own names of areas. Use: tablet__gap:8px",
        "A key sm, md, lg, xl or 2xl replaces that width.",
        "If a name equals a BEM block,",
        "- \"clauses\": {\"dark\": \"[data-theme=dark]_&\"}: your own names of clauses.",
        "Use: {$dark}color:white {$dark:hover}color:white.",
    ] {
        assert!(guide.contains(line), "guide lacks {line}: {guide}");
    }
    let commands = text(&cli(root.path(), &["guide", "commands"]));
    assert!(commands.contains("list areas, list clauses"), "{commands}");

    let schema: Value =
        serde_json::from_str(include_str!("../src/core/config/config-schema.json")).unwrap();
    for key in ["areas", "clauses"] {
        assert_eq!(
            schema["properties"][key]["additionalProperties"],
            json!(false),
            "{key}"
        );
    }
}

#[test]
fn a_bem_class_becomes_a_spell_only_with_an_area_of_that_name() {
    // What the guide warns about. `card__color:red` is an ordinary class
    // until the project names an area `card`.
    let (css, _) = built(&["card__color:red"], json!({}));
    assert_eq!(css, "");
    let (css, _) = built(
        &["card__color:red card__title"],
        json!({"areas": {"card": "(width>=900px)"}}),
    );
    assert_eq!(
        css,
        "@media (width>=900px){.card\\_\\_color\\:red{color:red;}}"
    );
}
