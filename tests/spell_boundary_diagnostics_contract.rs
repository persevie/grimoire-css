use std::{fs, process::Command};
use tempfile::tempdir;

/// Builds one page whose class attribute is `classes`, through the library or the CLI.
fn build_page(classes: &str, cli: bool) -> Result<String, String> {
    let root = tempdir().unwrap();
    let config_path = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    fs::write(
        root.path().join("index.html"),
        format!("<div class=\"{classes}\"></div>"),
    )
    .unwrap();
    fs::write(
        &config_path,
        serde_json::to_vec(&serde_json::json!({
            "optimize": true,
            "projects": [{"projectName":"main", "inputPaths":["index.html"], "output":"dist/main.css"}],
            "scrolls": [{"name":"chip", "spells":["background-color:$", "color:$"]}]
        }))
        .unwrap(),
    )
    .unwrap();
    if cli {
        let output = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
            .current_dir(root.path())
            .arg("build")
            .output()
            .unwrap();
        if !output.status.success() {
            return Err(format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ));
        }
    } else {
        grimoire_css_lib::build(root.path()).map_err(|error| format!("{error:?}"))?;
    }
    Ok(fs::read_to_string(root.path().join("dist/main.css")).unwrap())
}

#[test]
fn documented_2xl_area_builds_a_valid_escaped_selector() {
    for cli in [false, true] {
        let css = build_page("2xl__margin:0", cli).unwrap();
        assert_eq!(
            css, r"@media (width>=1536px){.\32 xl__margin\:0{margin:0}}",
            "cli={cli}"
        );
    }
}

#[test]
fn spells_joined_with_underscores_are_rejected_with_the_nested_spell() {
    for (classes, nested) in [
        ("display:grid_gap:16px", "gap:16px"),
        (
            "padding:24px_md__grid-template-columns:repeat(3,_1fr)",
            "md__grid-template-columns:repeat(3,",
        ),
        (
            "background-color:#2563eb_{:hover}color:#fff",
            "{:hover}color:#fff",
        ),
        ("margin:0_--gap:4px", "--gap:4px"),
    ] {
        for cli in [false, true] {
            let error = build_page(classes, cli).unwrap_err();
            assert!(
                error.contains("An underscore joins these spells."),
                "{classes}: {error}"
            );
            assert!(error.contains(nested), "{classes}: {error}");
            assert!(
                error.contains("Put a space between spells"),
                "{classes}: {error}"
            );
        }
    }
}

#[test]
fn values_with_underscores_or_equals_signs_remain_valid() {
    for (classes, expected) in [
        (
            "background-image:url(https://x.test/a?b=1&color:2)",
            "a?b=1&color:2",
        ),
        ("content:'a_color:b'", "a color:b"),
        ("font-family:Times_New_Roman", "Times New Roman"),
        ("width:calc(100%_-_8px)", "calc(100% - 8px)"),
        ("chip:#eee_#333", "background-color:#eee"),
        ("grid-template-columns:repeat(3,_1fr)", "repeat(3,1fr)"),
    ] {
        for cli in [false, true] {
            let css = build_page(classes, cli).unwrap_or_else(|error| panic!("{classes}: {error}"));
            assert!(css.contains(expected), "{classes}: {css}");
        }
    }
}

#[test]
fn a_clause_that_would_extend_the_class_name_is_rejected() {
    for (classes, fixed) in [
        (
            "{html[data-theme=dark]}color:red",
            "{_html[data-theme=dark]}color:red",
        ),
        ("{p}color:red", "{_p}color:red"),
        ("{hover}color:red", "{:hover}color:red"),
    ] {
        for cli in [false, true] {
            let error = build_page(classes, cli).unwrap_err();
            assert!(
                error.contains("so it joins the class"),
                "{classes}: {error}"
            );
            assert!(
                error.contains(&format!("Correct: {fixed}")),
                "{classes}: {error}"
            );
        }
        assert!(build_page(fixed, false).is_ok(), "{fixed}");
    }
}

#[test]
fn focus_on_descendants_or_the_element_itself_remains_valid() {
    for (classes, expected) in [
        ("{_>_p}color:red", r">p{color:red}"),
        ("{_p}color:red", r" p{color:red}"),
        ("{[disabled]}opacity:0.5", r"[disabled]{opacity:.5}"),
        ("{:hover}color:red", r":hover{color:red}"),
    ] {
        for cli in [false, true] {
            let css = build_page(classes, cli).unwrap_or_else(|error| panic!("{classes}: {error}"));
            assert!(css.ends_with(expected), "{classes}: {css}");
        }
    }
}

#[test]
fn digit_leading_class_names_transmute_to_callable_scrolls() {
    // The escaped selector must be valid CSS.
    let result =
        grimoire_css_lib::transmutator::transmute_css(r".\31 23 {color:red}", Default::default())
            .unwrap();
    assert_eq!(result.scrolls.len(), 1);
    assert_eq!(result.scrolls[0].name, "123");
    assert_eq!(result.scrolls[0].spells, ["color:red"]);
}

/// Runs the CLI build for two projects (`a.html`, `b.html`) and returns stdout.
fn cli_build_two_projects(a: &str, b: &str, jobs: &str) -> String {
    let root = tempdir().unwrap();
    let config_path = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    fs::write(
        root.path().join("a.html"),
        format!("<div class=\"{a}\"></div>"),
    )
    .unwrap();
    fs::write(
        root.path().join("b.html"),
        format!("<div class=\"{b}\"></div>"),
    )
    .unwrap();
    fs::write(
        &config_path,
        serde_json::to_vec(&serde_json::json!({
            "optimize": true,
            "projects": [
                {"projectName":"alpha", "inputPaths":["a.html"], "output":"dist/a.css"},
                {"projectName":"beta", "inputPaths":["b.html"], "output":"dist/"}
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root.path())
        .env("GRIMOIRE_CSS_JOBS", jobs)
        .arg("build")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn projects_without_spells_build_with_a_warning() {
    for jobs in ["1", "2"] {
        let stdout = cli_build_two_projects("grid gap-4 md:grid-cols-3", "display:grid", jobs);
        assert!(
            stdout.contains("Project 'alpha': found no spells in 1 input file(s)"),
            "jobs={jobs}: {stdout}"
        );
        assert!(stdout.contains("property:value"), "jobs={jobs}: {stdout}");
        assert!(!stdout.contains("Project 'beta'"), "jobs={jobs}: {stdout}");

        let stdout = cli_build_two_projects("display:flex", "bg-white p-6", jobs);
        assert!(
            stdout.contains("Project 'beta': found no spells"),
            "jobs={jobs}: {stdout}"
        );
        assert!(!stdout.contains("Project 'alpha'"), "jobs={jobs}: {stdout}");
    }
}

#[test]
fn the_class_can_stand_anywhere_in_a_clause_with_an_ampersand() {
    for (classes, end) in [
        ("{&:focus}border-color:red", ":focus{border-color:red}"),
        ("md__{&:hover}color:red", ":hover{color:red}}"),
        ("{.card:hover_&}color:red", "color:red}"),
    ] {
        for cli in [false, true] {
            let css = build_page(classes, cli).unwrap();
            assert!(css.ends_with(end), "{classes}: {css}");
        }
    }
}

#[test]
fn ampersand_inside_attribute_values_remains_valid() {
    for cli in [false, true] {
        // Single quotes: the helper wraps the classes in a double-quoted attribute.
        let css = build_page("{[data-x='a&b']}color:red", cli).unwrap();
        assert!(css.ends_with(r"[data-x=a\&b]{color:red}"), "{css}");
    }
}

#[test]
fn a_prefix_that_is_not_an_area_leaves_an_ordinary_class() {
    for classes in [
        "hover__background-color:red",
        "dark__color:white",
        "tablet__chip:#eee_#333",
        "block__color:red",
    ] {
        for cli in [false, true] {
            assert_eq!(build_page(classes, cli).unwrap(), "", "{classes}");
        }
    }
}

#[test]
fn media_query_areas_and_bem_classes_remain_valid() {
    for (classes, expected) in [
        ("sm__color:red", "@media (width>=640px)"),
        ("print__color:red", "@media print"),
        ("PRINT__color:red", "@media print"),
        ("(width>=900px)__color:red", "@media (width>=900px)"),
        (
            "(prefers-color-scheme:dark)__color:red",
            "prefers-color-scheme:dark",
        ),
        (
            "print,_screen_and_(min-width:_768px)__color:red",
            "@media print,screen and (width>=768px)",
        ),
        ("card__title color:red", ".color\\:red{color:red}"),
    ] {
        for cli in [false, true] {
            let css = build_page(classes, cli).unwrap_or_else(|error| panic!("{classes}: {error}"));
            assert!(css.contains(expected), "{classes}: {css}");
        }
    }
}

#[test]
fn migrated_custom_media_types_stay_literal_and_build() {
    // Valid CSS with a non-standard media type migrates with an explicit comment
    // marker, which the area check leaves as written.
    let result = grimoire_css_lib::transmutator::transmute_css(
        "@media foo { .card { color: red } } @media print { .card { color: blue } }",
        Default::default(),
    )
    .unwrap();
    assert_eq!(
        result.scrolls[0].spells,
        ["/**/foo__color:red", "print__color:blue"]
    );
    for cli in [false, true] {
        let css = build_page("/**/foo__color:red", cli).unwrap();
        assert!(css.contains("@media foo"), "{css}");
    }
}

/// Builds a page with the given shared/critical entries; returns (shared CSS, page HTML).
fn build_with_entries(shared: serde_json::Value, critical: serde_json::Value) -> (String, String) {
    let root = tempdir().unwrap();
    let config_path = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    fs::write(
        root.path().join("index.html"),
        "<div class=\"color:red\"></div>",
    )
    .unwrap();
    fs::write(
        root.path().join("page.html"),
        "<html><head></head><body></body></html>",
    )
    .unwrap();
    fs::write(
        &config_path,
        serde_json::to_vec(&serde_json::json!({
            "optimize": true,
            "projects": [{"projectName":"main", "inputPaths":["index.html"], "output":"dist/main.css"}],
            "shared": shared,
            "critical": critical
        }))
        .unwrap(),
    )
    .unwrap();
    grimoire_css_lib::build(root.path()).unwrap();
    // The schema accepts the key too (schema validation ships with the MCP feature).
    #[cfg(feature = "mcp")]
    {
        let report = grimoire_css_lib::analyzer::Analyzer::validate_config(root.path()).unwrap();
        assert!(report.valid, "{report:?}");
    }
    (
        fs::read_to_string(root.path().join("dist/shared.css")).unwrap_or_default(),
        fs::read_to_string(root.path().join("page.html")).unwrap(),
    )
}

#[test]
fn optional_reset_is_prepended_to_shared_and_critical_entries() {
    let (shared, page) = build_with_entries(
        serde_json::json!([{"output":"dist/shared.css", "reset": true, "styles":["margin:8px"]}]),
        serde_json::json!([{"fileToInlinePaths":["page.html"], "reset": true}]),
    );
    for css in [&shared, &page] {
        assert!(css.contains("box-sizing:border-box"), "{css}");
        assert!(
            css.contains("letter-spacing:inherit;color:inherit"),
            "{css}"
        );
        assert!(!css.contains("focus-visible"), "{css}");
    }
    // Authored styles come after the reset, so they win the cascade.
    let reset_at = shared.find("box-sizing").unwrap();
    assert!(shared.find(".margin\\:8px").unwrap() > reset_at, "{shared}");
}

#[test]
fn reset_is_off_unless_requested() {
    let (shared, page) = build_with_entries(
        serde_json::json!([{"output":"dist/shared.css", "styles":["margin:8px"]}]),
        serde_json::json!([{"fileToInlinePaths":["page.html"], "reset": false, "styles":["color:blue"]}]),
    );
    assert!(!shared.contains("box-sizing"), "{shared}");
    assert!(!page.contains("box-sizing"), "{page}");
}

#[test]
fn pseudo_class_names_without_colons_are_rejected_with_the_right_form() {
    for (classes, suggestion) in [
        ("{_hover_>_div}opacity:1", "{:hover_>_div}"),
        ("{_checked_~_span}color:red", "{:checked_~_span}"),
        ("{_before}content:'x'", "{::before}"),
    ] {
        for cli in [false, true] {
            let error = build_page(classes, cli).unwrap_err();
            assert!(error.contains("without ':"), "{classes}: {error}");
            assert!(
                error.contains(&format!("Correct: {suggestion}")),
                "{classes}: {error}"
            );
        }
    }
    let error = build_page("{has(input:checked)_>_span}color:red", false).unwrap_err();
    assert!(
        error.contains("Correct: {:has(input:checked)_>_span}color:red"),
        "{error}"
    );
}

#[test]
fn pseudo_classes_with_colons_and_element_descendants_remain_valid() {
    for (classes, expected) in [
        ("{:hover_>_div}opacity:1", ":hover>div{opacity:1}"),
        ("{:checked_~_span}color:red", ":checked~span{color:red}"),
        ("{_p}color:red", " p{color:red}"),
        ("{_>_div}color:red", ">div{color:red}"),
    ] {
        for cli in [false, true] {
            let css = build_page(classes, cli).unwrap_or_else(|error| panic!("{classes}: {error}"));
            assert!(css.ends_with(expected), "{classes}: {css}");
        }
    }
}

#[test]
fn a_state_before_a_clause_leaves_an_ordinary_class() {
    for classes in [
        "enabled:{:hover}background-color:#374151",
        "md__focus:{:hover}color:red",
    ] {
        assert_eq!(build_page(classes, false).unwrap(), "", "{classes}");
    }
    assert!(build_page("md__{:focus:hover}color:red", false).is_ok());
}

#[test]
fn colon_classes_that_are_not_spells_are_unaffected() {
    for classes in [
        "md:flex",
        "hover:bg-red-500",
        "lg:hover:text-[#fff]",
        "a:b:c",
    ] {
        for cli in [false, true] {
            build_page(classes, cli).unwrap_or_else(|error| panic!("{classes}: {error}"));
        }
    }
}
