//! A token that the project declares in CSS is read as `$name`; the CSS keeps
//! `var(--name)`.

use grimoire_css_lib::{
    BuildSession, Cancellation, Change, ChangeSet, CssTokens, MemorySettings, SessionOptions,
    build_in_memory,
    config::{ConfigInMemory, ConfigInMemoryEntry},
};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command, process::Output};
use tempfile::{TempDir, tempdir};

const THEME: &str = r#"
:root {
  --space-2: 8px;
  --cols: 3;
  --brand: #5759ff;
  --text-sm: 14px;
  --text-lg: 20px;
}
body[theme="light"] { --blue-9: #5759ff; --surface: #ffffff; }
body[theme="dark"] { --blue-9: #6c6eff; --surface: #111111; }
"#;

/// A project with `grimoire/theme.css` in `shared.styles` and the classes in `index.html`.
fn project(classes: &[&str], extra: Value) -> TempDir {
    let root = tempdir().unwrap();
    let config_path = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    fs::write(root.path().join("grimoire/theme.css"), THEME).unwrap();
    fs::write(root.path().join("other.css"), ":root{--elsewhere:1px}").unwrap();
    let body = classes
        .iter()
        .map(|class| format!("<p class=\"{class}\">x</p>\n"))
        .collect::<String>();
    fs::write(
        root.path().join("index.html"),
        format!(
            "<!doctype html><html><head><link rel=\"stylesheet\" href=\"dist/shared.css\"><link rel=\"stylesheet\" href=\"dist/styles.css\"></head><body>\n{body}</body></html>\n"
        ),
    )
    .unwrap();
    let mut config = json!({
        "projects": [{"inputPaths": ["index.html"], "output": "dist/styles.css"}],
        "shared": [{"output": "dist/shared.css", "styles": ["grimoire/theme.css"]}]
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

fn built(classes: &[&str], extra: Value) -> String {
    let root = project(classes, extra);
    let output = cli(root.path(), &["build"]);
    assert!(output.status.success(), "{classes:?}: {}", text(&output));
    fs::read_to_string(root.path().join("dist/styles.css")).unwrap()
}

fn build_error(classes: &[&str], extra: Value) -> String {
    let root = project(classes, extra);
    let output = cli(root.path(), &["build"]);
    assert!(!output.status.success(), "{classes:?} must stop the build");
    assert!(!root.path().join("dist/styles.css").exists());
    text(&output)
}

#[cfg(feature = "analyzer")]
fn lint(root: &Path) -> Value {
    let output = cli(root, &["lint"]);
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)))
}

#[test]
fn a_css_token_stays_a_reference() {
    // The class is the written token; the value is `var(--name)`.
    assert_eq!(
        built(&["padding:$space-2"], json!({})),
        r".padding\:\$space-2{padding:var(--space-2);}"
    );
    assert_eq!(
        built(&["color:$blue-9"], json!({})),
        r".color\:\$blue-9{color:var(--blue-9);}"
    );
    assert_eq!(
        built(&["margin:calc($space-2_*_2)_auto"], json!({})),
        r".margin\:calc\(\$space-2\_\*\_2\)\_auto{margin:calc(var(--space-2) * 2) auto;}"
    );
    assert_eq!(
        built(&["md__{:hover}border:1px_solid_$(blue-9)"], json!({})),
        r"@media (min-width: 768px){.md\_\_\{\:hover\}border\:1px\_solid\_\$\(blue-9\):hover{border:1px solid var(--blue-9);}}"
    );
}

#[test]
fn a_css_token_with_one_declaration_gives_its_value_to_a_build_function() {
    assert_eq!(
        built(&["color:g-rgba($brand_0.5)"], json!({})),
        r".color\:g-rgba\(\$brand\_0\.5\){color:#5759ff80;}"
    );
    let fluid = built(&["font-size:mfs($text-sm_$text-lg)"], json!({}));
    assert!(fluid.contains("font-size:clamp(14px,"), "{fluid}");
    assert!(fluid.contains("20px);"), "{fluid}");
    assert!(!fluid.contains("var("), "{fluid}");
    // The same token outside the function is a reference.
    let both = built(
        &[
            "border:1px_solid_$brand",
            "outline-color:g-darken($brand_10)",
        ],
        json!({}),
    );
    assert!(both.contains("border:1px solid var(--brand);"), "{both}");
    assert!(!both.contains("outline-color:var("), "{both}");
}

#[test]
fn a_token_of_themes_in_a_build_function_stops_the_build() {
    let error = build_error(&["color:g-rgba($blue-9_0.5)"], json!({}));
    assert!(
        error.contains(
            "Token '$blue-9' has 2 values in the CSS of the project, so g-rgba cannot compute a result at build time."
        ),
        "{error}"
    );
    assert!(error.contains("\"variables\""), "{error}");
    let error = build_error(&["font-size:mfs($(surface)_20px)"], json!({}));
    assert!(error.contains("Token '$surface' has 2 values"), "{error}");

    #[cfg(feature = "analyzer")]
    {
        let root = project(&["color:g-rgba($blue-9_0.5)", "color:$blue-9"], json!({}));
        let report = lint(root.path());
        let errors = report["errors"].as_array().unwrap();
        assert_eq!(errors.len(), 1, "{report}");
        assert_eq!(errors[0]["code"], "css_token_in_build_function");
        assert_eq!(
            errors[0]["occurrence"]["token"],
            "color:g-rgba($blue-9_0.5)"
        );
    }
}

#[test]
fn a_unit_after_a_number_token_multiplies_it() {
    assert_eq!(
        built(&["width:$(cols)px"], json!({})),
        r".width\:\$\(cols\)px{width:calc(var(--cols) * 1px);}"
    );
    assert_eq!(
        built(&["width:$colsrem"], json!({})),
        r".width\:\$colsrem{width:calc(var(--cols) * 1rem);}"
    );
    assert_eq!(
        built(&["width:$(cols)%"], json!({})),
        r".width\:\$\(cols\)\%{width:calc(var(--cols) * 1%);}"
    );
    let error = build_error(&["width:$(space-2)px"], json!({}));
    assert!(
        error.contains("Token '$space-2' is declared in CSS, so only a unit can follow it"),
        "{error}"
    );
    let error = build_error(&["width:$(cols)wide"], json!({}));
    assert!(
        error.contains("Token '$cols' is declared in CSS"),
        "{error}"
    );
    let error = build_error(&["width:$space-2px"], json!({}));
    assert!(error.contains("Unknown variable '$space-2px'"), "{error}");
}

#[test]
fn a_config_variable_keeps_its_meaning_and_one_name_has_one_place() {
    let css = built(
        &["color:$ink", "padding:$space-2", "color:g-rgba($ink_0.5)"],
        json!({"variables": {"ink": "#102030"}}),
    );
    assert!(css.contains("color:#102030;"), "{css}");
    assert!(css.contains("padding:var(--space-2);"), "{css}");
    assert!(css.contains("color:#10203080;"), "{css}");

    let error = build_error(&["color:red"], json!({"variables": {"brand": "#000"}}));
    assert!(
        error.contains("Token 'brand' is set in two places: \"variables.brand\" in the config and --brand in grimoire/theme.css."),
        "{error}"
    );
}

#[test]
fn an_unknown_name_stops_the_build_with_a_hint_from_both_kinds() {
    // A file that is not in `styles` gives no token.
    let error = build_error(&["color:$blue-8"], json!({"variables": {"ink": "#102030"}}));
    assert!(error.contains("Unknown variable '$blue-8'."), "{error}");
    assert!(error.contains("Did you mean '$blue-9'?"), "{error}");
    let error = build_error(
        &["width:$elsewhere"],
        json!({"variables": {"ink": "#102030"}}),
    );
    assert!(error.contains("Unknown variable '$elsewhere'."), "{error}");
    assert!(
        error.contains("The config \"variables\" and the CSS of the project declare"),
        "{error}"
    );
    // The literal reference stays valid for a variable that the build does not know.
    assert_eq!(
        built(&["width:var(--elsewhere)"], json!({})),
        r".width\:var\(--elsewhere\){width:var(--elsewhere);}"
    );
}

#[test]
fn tokens_come_from_critical_styles_and_css_variables_too() {
    let css = built(
        &[
            "gap:$gutter",
            "color:$tone",
            "color:g-rgba($tone_0.5)",
            "width:$elsewhere",
        ],
        json!({
            "shared": [{
                "output": "dist/shared.css",
                "styles": ["grimoire/theme.css"],
                "cssVariables": {":root": {"gutter": "12px"}, ".dark": {"--gutter": "16px"}}
            }],
            "critical": [{
                "fileToInlinePaths": ["index.html"],
                "styles": ["other.css"],
                "cssVariables": {":root": {"tone": "#336699"}}
            }]
        }),
    );
    assert!(css.contains("gap:var(--gutter);"), "{css}");
    assert!(css.contains("color:var(--tone);"), "{css}");
    assert!(css.contains("color:#33669980;"), "{css}");
    assert!(css.contains("width:var(--elsewhere);"), "{css}");
}

#[test]
fn the_shared_stylesheet_keeps_the_text_of_the_file() {
    // Reading the tokens does not change what the build writes for the file.
    let root = project(&["padding:$space-2"], json!({}));
    assert!(cli(root.path(), &["build"]).status.success());
    let shared = fs::read_to_string(root.path().join("dist/shared.css")).unwrap();
    assert!(shared.contains(THEME), "{shared}");
}

#[test]
#[cfg(feature = "analyzer")]
fn the_token_mode_names_the_only_token_with_the_value() {
    let root = project(
        &[
            "color:#6C6EFF",
            "color:#5759ff",
            "padding:8px",
            "padding:$space-2",
            "color:$blue-9",
        ],
        json!({"tokens": "warn"}),
    );
    let report = lint(root.path());
    let mut found = report["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["occurrence"]["token"].as_str().unwrap().to_string(),
                item["message"].as_str().unwrap().to_string(),
            )
        })
        .collect::<Vec<_>>();
    found.sort();
    assert_eq!(
        found,
        [
            (
                "color:#5759ff".to_string(),
                "Color #5759ff in 'color:#5759ff' is not a token. Use one of $blue-9, $brand."
                    .to_string()
            ),
            (
                "color:#6C6EFF".to_string(),
                "Color #6C6EFF in 'color:#6C6EFF' is not a token. Use $blue-9.".to_string()
            ),
            (
                "padding:8px".to_string(),
                "Length 8px in 'padding:8px' is not a token. Use $space-2.".to_string()
            ),
        ]
    );
}

#[test]
fn a_session_of_files_reads_a_change_of_the_stylesheet() {
    let root = project(&["color:g-rgba($brand_0.5)", "gap:$gutter"], json!({}));
    let theme = root.path().join("grimoire/theme.css");
    fs::write(&theme, format!("{THEME}:root{{--gutter:4px}}")).unwrap();
    let cancel = Cancellation::default();
    let mut session = BuildSession::open(root.path(), SessionOptions::default()).unwrap();
    session.build(&cancel).unwrap();
    let css = root.path().join("dist/styles.css");
    assert!(
        fs::read_to_string(&css)
            .unwrap()
            .contains("color:#5759ff80;")
    );

    fs::write(
        &theme,
        format!("{THEME}:root{{--gutter:4px;--brand:#102030}}"),
    )
    .unwrap();
    let changed = session.apply(
        ChangeSet {
            changes: vec![Change::PathChanged(theme.clone())],
        },
        &cancel,
    );
    let error = match changed {
        Err(error) => format!("{error:?}"),
        Ok(_) => panic!("a second declaration of --brand must stop g-rgba"),
    };
    assert!(error.contains("Token '$brand' has 2 values"), "{error}");

    fs::write(
        &theme,
        THEME.replace("--brand: #5759ff", "--brand: #102030") + ":root{--gutter:4px}",
    )
    .unwrap();
    session
        .apply(
            ChangeSet {
                changes: vec![Change::PathChanged(theme)],
            },
            &cancel,
        )
        .unwrap();
    assert!(
        fs::read_to_string(&css)
            .unwrap()
            .contains("color:#10203080;")
    );
    session.close();
}

fn memory_config(content: &str, css_tokens: CssTokens) -> ConfigInMemory {
    ConfigInMemory {
        projects: vec![ConfigInMemoryEntry {
            name: "main".into(),
            content: vec![content.into()],
        }],
        variables: Some(vec![("ink".into(), "#102030".into())]),
        scrolls: None,
        custom_animations: Default::default(),
        browserslist_content: None,
        names: Default::default(),
        tokens: Default::default(),
        css_tokens,
    }
}

#[test]
fn a_build_and_a_session_in_memory_take_the_tokens_from_css_texts() {
    // A build in memory writes minified CSS.
    let source = "<p class=\"padding:$space-2 color:g-rgba($brand_0.5) color:$ink\">";
    let tokens = CssTokens::from_styles([THEME]);
    let output = build_in_memory(&memory_config(source, tokens.clone())).unwrap();
    let css = output[0].content.as_str();
    assert!(css.contains("padding:var(--space-2)"), "{css}");
    assert!(css.contains("color:#5759ff80"), "{css}");
    assert!(css.contains("color:#102030"), "{css}");

    let error = build_in_memory(&memory_config(source, CssTokens::default())).unwrap_err();
    assert!(
        format!("{error:?}").contains("Unknown variable"),
        "{error:?}"
    );
    let error = build_in_memory(&memory_config(
        source,
        CssTokens::from_styles([":root{--ink:red}"]),
    ))
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Token 'ink' is set in two places"),
        "{error}"
    );

    let cancel = Cancellation::default();
    let mut session =
        BuildSession::open_in_memory(memory_config(source, tokens), SessionOptions::default())
            .unwrap();
    session.build(&cancel).unwrap();
    let changed = session
        .apply(
            ChangeSet {
                changes: vec![Change::ConfigChanged(Some(MemorySettings {
                    variables: Some(vec![("ink".into(), "#102030".into())]),
                    css_tokens: CssTokens::from_styles([":root{--space-2:8px;--brand:#000000}"]),
                    ..Default::default()
                }))],
            },
            &cancel,
        )
        .unwrap();
    let css = changed.compiled_outputs[0].content.as_str();
    assert!(css.contains("color:#00000080"), "{css}");
    session.close();
}

#[test]
#[cfg(feature = "analyzer")]
fn the_tools_read_the_same_tokens() {
    let root = project(
        &["padding:$space-2", "color:$blue-9", "color:$ink"],
        json!({"variables": {"ink": "#102030"}}),
    );
    let vars: Value = serde_json::from_slice(&cli(root.path(), &["list", "vars"]).stdout).unwrap();
    let find = |name: &str| {
        vars["vars"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["name"] == name)
            .unwrap_or_else(|| panic!("{name}: {vars}"))
            .clone()
    };
    assert_eq!(find("ink"), json!({"name": "ink", "value": "#102030"}));
    assert_eq!(
        find("blue-9"),
        json!({"name": "blue-9", "value": "var(--blue-9)", "source": "css", "values": ["#5759ff", "#6c6eff"]})
    );
    assert_eq!(find("space-2")["values"], json!(["8px"]));

    let refs: Value =
        serde_json::from_slice(&cli(root.path(), &["refs", "$blue-9"]).stdout).unwrap();
    assert!(refs.to_string().contains("color:$blue-9"), "{refs}");

    let explain = text(&cli(root.path(), &["explain", "padding:$space-2"]));
    assert!(explain.contains("padding:var(--space-2)"), "{explain}");

    let report = lint(root.path());
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(report["warnings"], json!([]), "{report}");
}

#[test]
fn the_guide_describes_the_rule() {
    // The spells of the guide lines are the spells of the tests above.
    let root = project(&["padding:$space-2"], json!({}));
    let guide = text(&cli(root.path(), &["guide", "config"]));
    for part in ["padding:$space-2", "var(--space-2)", "\"styles\""] {
        assert!(guide.contains(part), "guide lacks {part}: {guide}");
    }
}
