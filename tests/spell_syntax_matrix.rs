//! Each spell builds into its CSS. `.c` is the escaped text of the spell.
use serde_json::json;
use std::{fs, process::Command};
use tempfile::tempdir;

fn build(token: &str) -> (bool, String, String) {
    let root = tempdir().unwrap();
    let config = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    let scrolls = json!([{"name": "chip", "spells": ["padding:$", "color:$"]}]);
    let value = json!({
        "projects": [{"inputPaths": ["index.html"], "output": "dist/styles.css"}],
        "variables": {"brand": "#2563eb"},
        "scrolls": scrolls,
    });
    fs::write(&config, serde_json::to_vec(&value).unwrap()).unwrap();
    fs::write(
        root.path().join("index.html"),
        format!("<p class=\"{token}\"></p>\n"),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root.path())
        .env("NO_COLOR", "1")
        .arg("build")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let css = fs::read_to_string(root.path().join("dist/styles.css")).unwrap_or_default();
    (output.status.success(), text, css)
}

/// `.c` for each escaped class, and no space around selector and rule punctuation.
fn normal(css: &str) -> String {
    let mut out = String::new();
    let mut chars = css.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '.' {
            let mut name = String::new();
            let mut escaped = false;
            while let Some(&next) = chars.peek() {
                if next == '\\' || next.is_alphanumeric() || next == '-' || next == '_' {
                    escaped |= next == '\\';
                    name.push(next);
                    chars.next();
                    if next == '\\' {
                        name.extend(chars.next());
                    }
                } else {
                    break;
                }
            }
            if escaped {
                out.push_str(".c");
            } else {
                out.push('.');
                out.push_str(&name);
            }
            continue;
        }
        out.push(ch);
    }
    let mut text = out.replace('"', "'").replace(";}", "}");
    for mark in ['>', '+', '~', '{', '}', ':', ',', ';'] {
        text = text.replace(&format!(" {mark}"), &mark.to_string());
        text = text.replace(&format!("{mark} "), &mark.to_string());
    }
    text.trim().trim_end_matches(';').replace('\n', "")
}

const MATRIX: &[(&str, &str)] = &[
    ("padding:1px_2px", ".c{padding:1px 2px}"),
    ("color:red_!important", ".c{color:red !important}"),
    ("--my_color:red", ".c{--my_color:red}"),
    ("--my|_color:red", ".c{--my_color:red}"),
    ("--a:1", ".c{--a:1}"),
    ("width:calc(100%_-_8px)", ".c{width:calc(100% - 8px)}"),
    ("width:calc(100%/3)", ".c{width:calc(100%/3)}"),
    (
        "background:url(http://x/a.png)",
        ".c{background:url(http://x/a.png)}",
    ),
    ("background:url(a|_b.png)", ".c{background:url(a_b.png)}"),
    ("grid-area:my|_area", ".c{grid-area:my_area}"),
    ("color:var(--my|_color)", ".c{color:var(--my_color)}"),
    (
        "border:var(--b,1px_solid_red)",
        ".c{border:var(--b,1px solid red)}",
    ),
    ("content:'a_b'", ".c{content:'a b'}"),
    ("-webkit-line-clamp:2", ".c{-webkit-line-clamp:2}"),
    ("{:hover}color:red", ".c:hover{color:red}"),
    (
        "{:disabled:hover}opacity:.5",
        ".c:disabled:hover{opacity:.5}",
    ),
    ("{:hover,:focus}color:red", ".c:hover,.c:focus{color:red}"),
    ("{::before}content:'x'", ".c::before{content:'x'}"),
    (
        "{:hover::before}content:'x'",
        ".c:hover::before{content:'x'}",
    ),
    ("{_a}color:red", ".c a{color:red}"),
    ("{>a}color:red", ".c>a{color:red}"),
    ("{:hover>a}color:red", ".c:hover>a{color:red}"),
    ("{_.block|_|_elem}color:red", ".c .block__elem{color:red}"),
    (
        "{[aria-current]}font-weight:600",
        ".c[aria-current]{font-weight:600}",
    ),
    (
        "{:has(input:checked)}color:red",
        ".c:has(input:checked){color:red}",
    ),
    ("{.card:hover_&}opacity:1", ".card:hover .c{opacity:1}"),
    (
        "{[data-theme=dark]_&}color:#fff",
        "[data-theme=dark] .c{color:#fff}",
    ),
    (
        "{#on:checked~&}display:block",
        "#on:checked~.c{display:block}",
    ),
    ("{:hover,.dark_&}color:red", ".c:hover,.dark .c{color:red}"),
    ("md__gap:8px", "@media (min-width:768px){.c{gap:8px}}"),
    (
        "md__{:hover}color:red",
        "@media (min-width:768px){.c:hover{color:red}}",
    ),
    (
        "(width>=900px)__gap:8px",
        "@media (width>=900px){.c{gap:8px}}",
    ),
    ("print__display:none", "@media print{.c{display:none}}"),
    (
        "@container_(width>=480px)__gap:8px",
        "@container (width>=480px){.c{gap:8px}}",
    ),
    (
        "md__@supports_(display:grid)__gap:8px",
        "@media (min-width:768px){@supports (display:grid){.c{gap:8px}}}",
    ),
    ("color:$brand", ".c{color:#2563eb}"),
    (
        "font-size:mfs(16px_24px_320px_1600px)",
        ".c{font-size:clamp(16px,0.625vw + 14px,24px)}",
    ),
    ("color:g-invert(#000)", ".c{color:#ffffff}"),
    ("chip:4px_#333", ".c{padding:4px}.c{color:#333}"),
    (
        "md__chip:4px_#333",
        "@media (min-width:768px){.c{padding:4px}.c{color:#333}}",
    ),
    (
        "{:hover}chip:4px_#333",
        ".c:hover{padding:4px}.c:hover{color:#333}",
    ),
];

#[test]
fn each_spell_of_the_matrix_builds_into_its_css() {
    let mut failures = Vec::new();
    for (token, want) in MATRIX {
        let (ok, text, css) = build(token);
        if !ok || normal(&css) != normal(want) {
            failures.push(format!(
                "{token}\n  want {}\n  got  {}\n  {}",
                normal(want),
                normal(&css),
                text.lines().find(|l| l.contains(" x ")).unwrap_or("")
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {}:\n{}",
        failures.len(),
        MATRIX.len(),
        failures.join("\n")
    );
}

#[test]
fn the_mrs_function_builds_its_media_rules() {
    let (ok, text, css) = build("font-size:mrs(12px_36px_480px_1280px)");
    assert!(ok, "{text}");
    assert!(css.contains("font-size:12px"), "{css}");
    assert!(css.contains("min-width: 480px"), "{css}");
}

#[test]
fn other_classes_stay_plain() {
    for token in [
        "md:flex",
        "hover:underline",
        "[&_p]:mt-2",
        "[&[data-state=open]>svg]:rotate-180",
        "data-[state=open]:bg-x",
        "widget[name=value",
        "{active}",
        "screen__title",
        "print__header",
        "block__elem:hover",
        "color=red",
        "display=flex",
    ] {
        let (ok, text, css) = build(token);
        assert!(ok, "{token}: {text}");
        assert!(css.trim().is_empty(), "{token}: {css}");
    }
}

#[test]
fn an_at_rule_comes_after_a_base_rule_in_any_written_order() {
    let (ok, text, css) = build("@container_(width>=1px)__gap:1px gap:2px");
    assert!(ok, "{text}");
    assert!(
        css.find("gap:2px").unwrap() < css.find("@container").unwrap(),
        "{css}"
    );
}

#[test]
fn a_unicode_area_builds_in_a_chain() {
    let (ok, text, css) = build("md__@layer_тема/*комментарий*/__color:red");
    assert!(ok, "{text}");
    assert!(css.contains("@layer тема/*комментарий*/{"), "{css}");
    assert!(css.contains("{color:red;}"), "{css}");
}

#[test]
fn structural_characters_inside_an_area_string_do_not_split_the_chain() {
    let (ok, text, css) = build("@supports_(font-family:')(')__@container_(width>=480px)__gap:8px");
    assert!(ok, "{text}");
    assert!(
        css.contains("@supports (font-family:')('){@container (width>=480px){"),
        "{css}"
    );
    assert!(css.contains("{gap:8px;}"), "{css}");
}

fn expect_error(token: &str, message: &str, fixed: &str) {
    let (ok, text, _) = build(token);
    assert!(!ok, "{token} was accepted: {text}");
    assert!(text.contains(message), "{token}: {text}");
    assert!(
        text.contains(&format!("Correct: {fixed}")),
        "{token}: {text}"
    );
    let (ok, text, css) = build(fixed);
    assert!(ok, "{fixed} does not build: {text}");
    assert!(!css.trim().is_empty(), "{fixed}: no CSS");
}

#[test]
fn forms_that_have_one_meaning_stop_the_build_with_a_fix_that_builds() {
    expect_error("{a}color:red", "joins the class", "{_a}color:red");
    expect_error(
        "width:calc(100%-8px)",
        "needs a space",
        "width:calc(100%_-_8px)",
    );
    expect_error(
        "width:min(1px+2px,3px)",
        "needs a space",
        "width:min(1px_+_2px,3px)",
    );
    expect_error("hover:color:red", "is not a spell", "{:hover}color:red");
    expect_error("md:color:red", "is not a spell", "md__color:red");
    expect_error(
        "md:hover:color:red",
        "is not a spell",
        "md__{:hover}color:red",
    );
    expect_error(
        "display:grid_gap:8px",
        "contains another spell",
        "display:grid gap:8px",
    );
    expect_error(
        "(width>=1px)(width<9px)__gap:1px",
        "without 'and'",
        "(width>=1px)_and_(width<9px)__gap:1px",
    );
}

#[test]
fn a_selector_written_as_a_class_and_an_open_class_quote_stop_the_build() {
    let (ok, text, _) = build("#a:checked_+_&");
    assert!(!ok && text.contains("is not a spell"), "{text}");
    let (ok, text, _) = build("gap:1px type=");
    assert!(!ok && text.contains("no closing quote"), "{text}");
}

#[test]
fn values_that_are_valid_without_spaces_build() {
    // No error for these.
    for token in [
        "width:calc(-1*var(--x))",
        "width:calc(2*3px)",
        "width:calc(100%)",
        "width:calc(1e-3*1px)",
        "margin:-1px_-2px",
    ] {
        let (ok, text, css) = build(token);
        assert!(ok, "{token}: {text}");
        assert!(!css.trim().is_empty(), "{token}");
    }
}

fn expect_warning(token: &str, words: &str, has_css: bool) {
    let (ok, text, css) = build(token);
    assert!(ok, "{token}: {text}");
    assert!(text.contains(words), "{token}: {text}");
    assert_eq!(!css.trim().is_empty(), has_css, "{token}: {css}");
}

#[test]
fn fragile_forms_give_a_warning_and_do_not_stop_the_build() {
    expect_warning("{.my_class}color:red", "|_", true);
    expect_warning("@foo_(x)__gap:1px", "@foo", true);
    expect_warning("colr:red", "color", false);
    expect_warning("{:hover}colr:red", "color", true);
    expect_warning("md__colr:red", "color", true);
    expect_warning("color:", "no value", false);
    expect_warning("color:red;", "';'", true);
    expect_warning("{&div}color:red", "continues the class", true);
}

#[test]
fn a_css_rule_with_a_semicolon_is_written_without_it() {
    let (_, _, css) = build("color:red;");
    assert!(normal(&css).contains("{color:red}"), "{css}");
    assert!(!css.contains("red;;"), "{css}");
}

#[test]
fn no_message_for_foreign_classes() {
    for token in [
        "md:flex",
        "file:bg-red",
        "hover:underline",
        "{active}",
        "screen__title",
    ] {
        let (ok, text, _) = build(token);
        assert!(ok, "{token}: {text}");
        assert!(!text.contains("warning"), "{token}: {text}");
    }
}

#[test]
fn a_custom_property_can_spell_its_underscore_in_both_places() {
    let (ok, out, css) = build("--brand|_color:#333 color:var(--brand|_color)");
    assert!(ok, "{out}");
    assert!(css.contains("{--brand_color:#333;}"), "{css}");
    assert!(css.contains("{color:var(--brand_color);}"), "{css}");
}

#[test]
fn the_summary_names_each_at_rule_and_a_container_is_not_a_window_width() {
    let (ok, out, _) =
        build("@container_(width>=480px)__gap:8px md__@supports_(display:grid)__gap:9px");
    assert!(ok, "{out}");
    assert!(out.contains("@media from 768px"), "{out}");
    assert!(!out.contains("480px;"), "{out}");
    assert!(out.contains("; @container (width>=480px)"), "{out}");
    assert!(out.contains("; @supports (display:grid)"), "{out}");
    assert!(!out.contains("states"), "{out}");
}

fn build_file(name: &str, text: &str) -> (bool, String, String) {
    let root = tempdir().unwrap();
    let config = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(
        &config,
        serde_json::to_vec(&json!({
            "projects": [{"inputPaths": [name], "output": "dist/styles.css"}],
            "scrolls": [{"name": "badge", "spells": ["color:red"]}],
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(root.path().join(name), text).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root.path())
        .arg("build")
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&output.stdout).into_owned();
    let css = fs::read_to_string(root.path().join("dist/styles.css")).unwrap_or_default();
    (output.status.success(), out, css)
}

#[test]
fn a_spell_counts_in_any_file_and_in_any_place() {
    for (name, text) in [
        ("a.md", "Use gap:8px here"),
        ("a.yml", "classes: gap:8px margin:0"),
        ("a.txt", "gap:8px"),
        ("a.html", "<p class=gap:8px></p>"),
        ("a.html", "<!-- gap:8px -->"),
        ("a.ts", "const a = \"top:1px\\n  gap:8px\";"),
        (
            "a.ts",
            "const partial = '<style>'; const a = \"gap:8px\"; const block = '<style>p{top:0}</style>';",
        ),
        ("a.py", "s = \"\"\"top:1px\ngap:8px\"\"\""),
        ("a.vue", "<x :class=\"{ 'gap:8px': on }\"></x>"),
        ("a.vue", "<x v-bind:class=\"[on ? 'gap:8px' : '']\"></x>"),
    ] {
        let (ok, out, css) = build_file(name, text);
        assert!(ok, "{name}: {out}");
        assert!(css.contains("{gap:8px;}"), "{name} {text}: {css}");
    }
}

#[test]
fn css_in_a_style_attribute_or_block_is_not_a_spell() {
    for (name, text) in [
        ("a.html", "<p style=\"color:red;gap:8px\"></p>"),
        ("a.html", "<p style=\"color:red;\n  gap:8px\"></p>"),
        ("a.html", "<p STYLE \n= 'color:red;gap:8px'></p>"),
        ("a.html", "<p style=color:red></p>"),
        ("a.html", "<p>Don't</p><p style=\"color:red\"></p>"),
        ("a.html", r#"<p>He said "hello</p><p style="gap:8px"></p>"#),
        (
            "a.html",
            r#"<p>He said "hello</p><style>a{content:"gap:8px";}</style>"#,
        ),
        ("a.html", "Don't use <style>a{content:'x';gap:8px }</style>"),
        (
            "a.html",
            r#"<style title="literal </style>">a { gap:8px }</style>"#,
        ),
        (
            "a.ts",
            r#"const literal = '<p title="quoted" style="gap:8px"></p>';"#,
        ),
        ("a.html", "<p style=\"badge\"></p>"),
        ("a.html", "<style>a{margin:0;gap:8px}</style>"),
        (
            "a.html",
            "<style>a{content:'class=\"gap:8px\" badge'}</style>",
        ),
        (
            "a.html",
            "<STYLE media=\"print\">\n.a { gap:8px }\n</STYLE>",
        ),
        ("a.css", "--brand: #333;\n--gap: 8px;"),
    ] {
        let (ok, out, css) = build_file(name, text);
        assert!(ok, "{name}: {out}");
        assert!(!css.contains('{'), "{text}: {css}");
    }
    // After the block, a spell counts again.
    let (_, _, css) = build_file(
        "a.html",
        "<p>Don't</p><style>p { content:'x'; top:0 }</style><p class=\"gap:8px\"></p>",
    );
    assert!(
        css.contains("{gap:8px;}") && !css.contains("{top:0;}"),
        "{css}"
    );
    let (ok, text, css) = build_file(
        "a.html",
        r#"<script>const partial='<style>'; const live="gap:8px"; const block='<style>a{top:0}</style>';</script><p class="width:2px"></p>"#,
    );
    assert!(ok, "{text}");
    assert!(
        css.contains("{gap:8px;}") && css.contains("{width:2px;}"),
        "{css}"
    );
    assert!(!css.contains("{top:0;}"), "{css}");
}

#[test]
fn literal_style_boundaries_preserve_neighboring_html_and_jsx_spells() {
    for (name, source, has_width) in [
        (
            "a.tsx",
            r#"const x = <C {...(value > 1 ? high : low)} style="color:red" className="gap:8px" />;"#,
            false,
        ),
        (
            "a.html",
            r#"<style data-x={value}/>.x{ color:red }</style><p class="gap:8px"></p>"#,
            false,
        ),
        (
            "a.html",
            r#"<style data-x={value} />.x{ color:red }</style><p class="gap:8px"></p>"#,
            false,
        ),
        (
            "a.html",
            r#"<style />.x{ content:"<style>"; color:red }</style><p class="gap:8px"></p>"#,
            false,
        ),
        (
            "a.html",
            r#"<style data-path = foo/>.x{ color:red }</style><p class="gap:8px"></p>"#,
            false,
        ),
        (
            "a.html",
            r#"<p>Our teachers</p> teachers' <style>.x{ content:'test'; color:red }</style><p class="gap:8px"></p>"#,
            false,
        ),
        (
            "a.tsx",
            "const view = <div>{\"<style>\" + \"gap:8px\"}</div>;\nconst classes = \"width:2px\";",
            true,
        ),
        (
            "a.tsx",
            r#"const x = <><style data-x={v}/><p className="gap:8px"/></>;"#,
            false,
        ),
        (
            "a.tsx",
            r#"const x = <div>{ok && "<style>"}</div>; const s = "gap:8px";"#,
            false,
        ),
        (
            "a.tsx",
            r#"const x = <div>{ok && "a\" <style>"}</div>; const s = "gap:8px";"#,
            false,
        ),
        (
            "a.tsx",
            r#"const x = <>Hello{ok ? null : "<style>"}{() => "<style>"}</>; const s = "gap:8px";"#,
            false,
        ),
        (
            "a.html",
            r#"<div>Sample = "<style>.x{ content:"x"; color:red }</style>"</div><p class="gap:8px"></p>"#,
            false,
        ),
        (
            "a.tsx",
            r#"const x = <><style data-x = {v}/><p className="gap:8px"/></>;"#,
            false,
        ),
        (
            "a.tsx",
            r#"const x = <><style data-x={() => v}/><p className="gap:8px"/></>;"#,
            false,
        ),
        (
            "a.tsx",
            r#"const x = <div>Here's {ok && "<style>"}</div>; const s = "gap:8px";"#,
            false,
        ),
        (
            "a.tsx",
            r#"const x = <div>He said "word{ok && "<style>"}</div>; const s = "gap:8px";"#,
            false,
        ),
        (
            "a.html",
            r#"<div>{ '<style>.x { content:"x"; color:red }</style>' }</div><b class="gap:8px"></b>"#,
            false,
        ),
    ] {
        let (ok, text, css) = build_file(name, source);
        assert!(ok, "{text}");
        assert!(css.contains("{gap:8px;}"), "{source}: {css}");
        assert_eq!(css.contains("{width:2px;}"), has_width, "{source}: {css}");
        assert!(!css.contains("{color:red;}"), "{source}: {css}");
    }
}

#[test]
fn style_body_boundaries_use_the_accepted_context() {
    let cases = [
        (
            r#"const view = <div><style /><p class="color:red"/><style>.x{ color:blue }</style></div>; gap:8px"#,
            r".gap\:8px{gap:8px;}",
        ),
        (
            r#"const view = <><style /><p class="gap:8px"/></>;"#,
            r".gap\:8px{gap:8px;}",
        ),
        (r#"<p style="color:red"#, r".color\:red{color:red;}"),
        (
            r#"gap:8px <style>color:blue</style odd='color:red"#,
            r".gap\:8px{gap:8px;}",
        ),
        (
            "const x = '<style>color:red\u{2028} <p class=\"gap:8px\"></p>",
            r".gap\:8px{gap:8px;}",
        ),
        (
            r#"const x = `<style>color:red${"gap:8px"} color:blue</style>`;"#,
            r".gap\:8px{gap:8px;}",
        ),
        (
            r#"const x = `<style>${"gap:8px"} color:blue ${"color:red"}</style>`;"#,
            r".gap\:8px{gap:8px;}.color\:red{color:red;}",
        ),
    ];
    for (source, expected) in cases {
        for file in ["a.html", "a.tsx", "a.txt", "a.odd"] {
            let (ok, text, css) = build_file(file, source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, expected, "{file}: {source}");
        }
    }
}

#[test]
fn html_text_and_script_keep_their_own_body_boundaries() {
    let gap = r#"<p class="gap:8px"></p>"#;
    for file in ["a.html", "a.tsx", "a.txt", "a.odd"] {
        for element in [
            "title", "textarea", "xmp", "iframe", "noembed", "noframes", "noscript",
        ] {
            let source = format!("<{element}><style>color:red</style></{element}>{gap}");
            let (ok, text, css) = build_file(file, &source);
            assert!(ok, "{file}: {text}");
            assert_eq!(
                css, r".gap\:8px{gap:8px;}.color\:red{color:red;}",
                "{file}: {source}"
            );
        }
        for prefix in [
            "<script>// ",
            "<script>/* ",
            "<script>const s = \"<style>",
            "<script><!--<script></script> // ",
            "<script />// ",
        ] {
            let source = format!("{prefix}</script><style>color:red</style>{gap}");
            let (ok, text, css) = build_file(file, &source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, r".gap\:8px{gap:8px;}", "{file}: {source}");
        }
    }
}

#[test]
fn style_probes_stop_at_the_end_of_the_source_literal() {
    for (name, source) in [
        (
            "a.tsx",
            r#"const x = <div>{["<style>", <p className="gap:8px"/>, "</style>"]}</div>;"#,
        ),
        (
            "a.tsx",
            r#"const x = <div>{"<style>" + "gap:8px" + "</style>"}</div>;"#,
        ),
        (
            "a.tsx",
            r#"const x = <div>{"<style>.x{content:" + "gap:8px" + "}</style>"}</div>;"#,
        ),
        (
            "a.html",
            r#"<div>{ <style>.x { content:"x" attr(title); color:red }</style> }</div><p class="gap:8px"></p>"#,
        ),
        (
            "a.html",
            r#"<div>{ <style>@import "layout.css"; /* "note" */ [title="x"]{ color:red }</style> }</div><p class="gap:8px"></p>"#,
        ),
        (
            "a.ts",
            r#"const a = "<div style={x"; const b = "<p class='gap:8px'> }";"#,
        ),
        (
            "a.tsx",
            r#"const a = "<div style={x"; const b = <><style data-x={v > 1}/><p className="gap:8px"/></>;"#,
        ),
        (
            "a.ts",
            r#"const x = "<p style={color:red} class='gap:8px'>";"#,
        ),
        (
            "a.ts",
            r#"const fragment = "<p style=\"font-family:serif; gap:1px; \" class='gap:8px'></p>";"#,
        ),
        (
            "a.ts",
            r#"const fragment = "<p style=\"font-family:serif; gap:1px; "; const live = "gap:8px";"#,
        ),
    ] {
        let (ok, text, css) = build_file(name, source);
        assert!(ok, "{source}: {text}");
        assert_eq!(css, r".gap\:8px{gap:8px;}", "{source}");
    }
}

#[test]
fn nested_markup_text_does_not_own_source_quotes() {
    for source in [
        r#"const x = <div>{ok && <div>Here's {ok && "<style>"}</div>}</div>;
const y = <p className="gap:8px" />;"#,
        r#"const x = <div>{ok ? <div>He said "word {ok && "<style>"}</div> : "<style>"}</div>;
const y = <p className="gap:8px" />;"#,
        r#"const x = <div>{ok ? <p /> : "<style>"}</div>; const y = "gap:8px";"#,
        r#"const x = <div>{ok ? <div>Text "<style>.a {color:red}</style>"</div> : "<style>"}</div>;
const y = <p className="gap:8px" />;"#,
    ] {
        let (ok, text, css) = build_file("a.tsx", source);
        assert!(ok, "{source}: {text}");
        assert_eq!(css, r".gap\:8px{gap:8px;}", "{source}");
    }
}

#[test]
fn template_interpolations_keep_independent_source_quotes() {
    for source in [
        r#"const x = `gap:1px${ /[}]/.test(value) }gap:2px gap:8px`;"#,
        r#"const x = `gap:1px${ /*/ } */ 0 }gap:2px gap:8px`;"#,
        r#"const x = `gap:1px${ (a / b) <c > d }gap:2px gap:8px`;"#,
        r#"const x = `gap:1px${ /[\/}]/.test(value) }gap:2px gap:8px`;"#,
        r#"const x = `prefix ${"<style>" + "gap:8px"} suffix`;"#,
        r#"const x = `prefix ${`inner ${"<style>" + "gap:8px"} suffix`} suffix`;"#,
        r#"const x = <div>{ok ? `prefix ${"<style>" + "gap:8px"}` : "<style>"}</div>;"#,
        r#"const x = `prefix ${ok ? <div>Here's {ok && "<style>"}</div> : "gap:8px"} suffix`;"#,
        r#"const x = `color:red${value} ${"<style>" + "gap:8px"} width:${size}`;"#,
        r#"const x = `\${"<style>" + "gap:1px"} suffix`; const y = "gap:8px";"#,
        r#"const x = `${value}gap:1px gap:8px`;"#,
        r#"const x = `${left}${right}gap:1px gap:8px`;"#,
        r#"const x = `${value}<p class='gap:8px'></p>`;"#,
        r#"const x = `gap:1px${a<b}gap:2px gap:8px`;"#,
        r#"const x = `gap:1px${a <b > c}gap:2px gap:8px`;"#,
        r#"const x = <div className={`${`gap:1px${"gap:8px"}gap:3px`}gap:2px`}></div>;"#,
        r#"const x = `gap:1px${a++ <b > c}gap:2px gap:8px`;"#,
        r#"const x = `gap:1px${a-- <b > c}gap:2px gap:8px`;"#,
        r#"const x = `gap:1px${a /* comment */ <b > c}gap:2px gap:8px`;"#,
        r#"const x = `gap:1px${a! <b > c}gap:2px gap:8px`;"#,
        r#"const x = `${<div data-x={/* } */ true}>x</div>}gap:2px gap:8px`;"#,
        r#"<div className={`${ value }gap:2px gap:8px`}></div>"#,
        r#"<div className={`${ "gap:8px" }gap:2px`}></div>"#,
    ] {
        let (ok, text, css) = build_file("a.tsx", source);
        assert!(ok, "{source}: {text}");
        assert_eq!(css, r".gap\:8px{gap:8px;}", "{source}");
    }
}

#[test]
fn jsx_in_braced_attributes_preserves_style_boundaries() {
    for source in [
        r#"const x = <C node={<p style="color:red" />} className="gap:8px" />;"#,
        r#"const x = <C {...{node:<p style="color:red" />}} style="color:blue" className="gap:8px" />;"#,
        r#"const x = <C node={<style>{`.x { color:red }`}</style>} className="gap:8px" />;"#,
        r#"const x = <C node={<div>Here's <p style="color:red" /></div>} style="color:blue" className="gap:8px" />;"#,
        r#"const x = <div>{ok && <C node={<p style="color:red" />} className="gap:8px" />}</div>;"#,
        r#"const x = <C node={`${<p style="color:red" />}`} className="gap:8px" />;"#,
        r#"const x = `${<C node={<div>Here's <p style="color:red" /></div>} style="color:blue" />}gap:2px gap:8px`;"#,
        r#"const x = <C node={a /* comment */ <b > c ? <p style="color:red" /> : null} className="gap:8px" />;"#,
    ] {
        let (ok, text, css) = build_file("a.tsx", source);
        assert!(ok, "{source}: {text}");
        assert_eq!(css, r".gap\:8px{gap:8px;}", "{source}");
    }
}

#[test]
fn a_braced_style_value_excludes_its_nested_jsx_and_templates() {
    for source in [
        r#"const x = <C style={fn(<p>Here's {"color:red"}</p>)} className="gap:8px" />;"#,
        r#"const x = <C style={fn(<p>Here {"color:red"}</p>)} className="gap:8px" />;"#,
        r#"const x = <C style={fn(<p>Here's <em className="color:red" /></p>)} className="gap:8px" />;"#,
        r#"const x = <div>{<C style={fn(`${<p>Here's {"color:red"}</p>}`)} node={<p style="color:blue" />} className="gap:8px" />}</div>;"#,
    ] {
        let (ok, text, css) = build_file("a.tsx", source);
        assert!(ok, "{source}: {text}");
        assert_eq!(css, r".gap\:8px{gap:8px;}", "{source}");
    }
}

#[test]
fn typed_jsx_headers_keep_their_own_style_attributes() {
    for source in [
        r#"const x = <C style={fn(<Panel<string>> {"color:red"} </Panel>)}
 className="gap:8px" />;"#,
        r#"const x = <C style={fn(<Panel<Box<(x: string) => ">">>> {"color:red"} </Panel>)}
 className="gap:8px" />;"#,
        r#"const x = <C node={<Panel<string> style="color:red" />} className="gap:8px" />;"#,
        r#"const x = <Panel<Box</* > */ string>> style="color:red" className="gap:8px" />;"#,
        r#"const x = <Panel</* ' */ string> style="color:red" className="gap:8px" />;"#,
        r#"const x = <Panel</* ` */ string>style="color:red" className="gap:8px" />;"#,
        r#"const x = <Panel<string>style="color:red" className="gap:8px" />;"#,
        r#"const x = <Panel<string>{...props} style="color:red" className="gap:8px" />;"#,
        r#"const x = <Panel<string>{ /* forwarded props */ ...props } style="color:red" className="gap:8px" />;"#,
        r#"const x = <Panel<string>{ // forwarded props
 ...props } style="color:red" className="gap:8px" />;"#,
        r#"const x = <Panel<string>disabled style="color:red" className="gap:8px" />;"#,
        r#"const x = <Panel<string>é="value" style="color:red" className="gap:8px" />;"#,
        r#"const x = <Panel<string>className="gap:8px"style="color:red" />;"#,
        r#"const x = <div id="hero"style="color:red" className="gap:8px" />;"#,
    ] {
        let (ok, text, css) = build_file("a.tsx", source);
        assert!(ok, "{source}: {text}");
        assert_eq!(css, r".gap\:8px{gap:8px;}", "{source}");
    }
}

#[test]
fn unicode_separators_preserve_jsx_spread_and_following_attributes() {
    for trivia in [
        "/* forwarded */\u{00a0}",
        "// forwarded\u{2028}",
        "// forwarded\u{2029}",
    ] {
        let source = format!(
            r#"const x = <Panel<string>{{ {trivia}...props }} style="color:red" className="gap:8px" />;"#
        );
        for file in ["a.tsx", "a.html", "a.txt"] {
            let (ok, text, css) = build_file(file, &source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, r".gap\:8px{gap:8px;}", "{file}: {trivia:?}");
        }
    }
    let source = "const x = <style {/* forwarded */\u{feff}...props}/>; \
                  const y=\"gap:8px\"; const z=\"</style>\";";
    let (ok, text, css) = build_file("a.tsx", source);
    assert!(ok, "{text}");
    assert_eq!(css, r".gap\:8px{gap:8px;}");
}

#[test]
fn unicode_separators_preserve_jsx_attribute_and_regex_boundaries() {
    for source in [
        "const x = <Panel<string>{...props} style\u{feff}=\"color:red\" className=\"gap:8px\" />;",
        "const x = <Panel<string>{...props}\u{00a0}style=\"color:red\" className=\"gap:8px\" />;",
        "const x = <Panel<string> style=\u{00a0}{{css: \"color:red\"}} className=\"gap:8px\" />;",
        "const x = <Panel<string>{ ...\u{00a0}/}>/.test(\"x\") ? props : props } style=\"color:red\" className=\"gap:8px\" />;",
        "const x = <Panel<string>{ ...\u{2028}/}>/.test(\"x\") ? props : props } style=\"color:red\" className=\"gap:8px\" />;",
        "const x = <Panel<string>{ ...((count\u{00a0}/ 2) ? props : props) } style=\"color:red\" className=\"gap:8px\" />;",
    ] {
        for file in ["a.tsx", "a.html", "a.txt"] {
            let (ok, text, css) = build_file(file, source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, r".gap\:8px{gap:8px;}", "{file}: {source:?}");
        }
    }

    let (ok, text, css) = build_file(
        "a.html",
        "<p style\u{00a0}=\"color:red\" class=\"gap:8px\"></p>",
    );
    assert!(ok, "{text}");
    assert_eq!(css, r".gap\:8px{gap:8px;}.color\:red{color:red;}");
}

#[test]
fn jsx_self_closing_tags_allow_separators_before_the_final_angle() {
    let sources = [
        "const x = <style {...props}/\u{00a0}>; const y=\"gap:8px\"; const z=\"</style>\";",
        "const x = <Panel render={<style id=\"x\"/\u{00a0}>} style=\"color:red\" className=\"gap:8px\" />;",
        r#"const x = <Panel style={fn(<style id="x"/ >, "color:red")} className="gap:8px" />;"#,
    ];
    for source in sources {
        for file in ["a.tsx", "a.html", "a.txt"] {
            let (ok, text, css) = build_file(file, source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, r".gap\:8px{gap:8px;}", "{file}: {source:?}");
        }
    }
}

#[test]
fn jsx_header_evidence_applies_before_and_after_the_spread() {
    for source in [
        "const x = <div\u{00a0}style=\"color:red\" {...p} className=\"gap:8px\" />;",
        "const x = <div style\u{feff}=\"color:red\" {...p} className=\"gap:8px\" />;",
        "const x = <div style=\u{00a0}{{css: \"color:red\"}} {...p} className=\"gap:8px\" />;",
        "const x = <div style\u{2028}=\"color:red\" render={<C />}{...p} className=\"gap:8px\" />;",
    ] {
        for file in ["a.tsx", "a.html", "a.txt"] {
            let (ok, text, css) = build_file(file, source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, r".gap\:8px{gap:8px;}", "{file}: {source:?}");
        }
    }
    for source in [
        "<div style\u{00a0}=\"color:red\" data-x=\"{...p}\" class=\"gap:8px\"></div>",
        "<div style\u{00a0}=\"color:red\" data-x={...p} class=\"gap:8px\"></div>",
    ] {
        let (ok, text, css) = build_file("a.html", source);
        assert!(ok, "{text}");
        assert_eq!(css, r".gap\:8px{gap:8px;}.color\:red{color:red;}");
    }
}

#[test]
fn unicode_separators_delimit_proven_jsx_style_tags() {
    for source in [
        "const x = <style {...p}>{\"color:red\"}</style\u{00a0}>; const y=\"gap:8px\";",
        "const x = <style\u{00a0}{...p}>{\"color:red\"}</style>; const y=\"gap:8px\";",
        "const x = <style\u{feff} {...p}>{\"color:red\"}</style\u{2029}>; const y=\"gap:8px\";",
        "const x = <Panel render={<style>{\"color:red\"}</style\u{00a0}>} className=\"gap:8px\" />;",
    ] {
        for file in ["a.tsx", "a.html", "a.txt"] {
            let (ok, text, css) = build_file(file, source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, r".gap\:8px{gap:8px;}", "{file}: {source:?}");
        }
    }
    let (ok, text, css) = build_file(
        "a.html",
        "<style\u{00a0}><p class=\"gap:8px\"></p></style\u{00a0}>",
    );
    assert!(ok, "{text}");
    assert_eq!(css, r".gap\:8px{gap:8px;}");
}

#[test]
fn proven_jsx_markup_passes_its_mode_to_children_until_the_parent_closes() {
    for source in [
        "const x = <div {...p}><style\u{00a0}>{\"color:red\"}</style\u{00a0}><span className=\"gap:8px\" /></div>;",
        "const x = <Panel<string>><span style\u{feff}=\"color:red\" className=\"gap:8px\" /></Panel>;",
        "const x = <div {...p}><><span style\u{2028}=\"color:red\" className=\"gap:8px\" /></></div>;",
    ] {
        for file in ["a.tsx", "a.html", "a.txt"] {
            let (ok, text, css) = build_file(file, source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, r".gap\:8px{gap:8px;}", "{file}: {source:?}");
        }
    }
    for source in [
        "const x = <div {...p}><span /></div>; <p style\u{00a0}=\"color:green\"></p>",
        "const x = <div {...p}>{\"<p style\u{00a0}='color:green'></p>\"}</div>;",
    ] {
        let (ok, text, css) = build_file("a.html", source);
        assert!(ok, "{text}");
        assert_eq!(css, r".color\:green{color:green;}", "{source:?}");
    }
}

#[test]
fn jsx_case_preserves_components_and_props_distinct_from_style() {
    for source in [
        "const x = <div {...p}><Style\u{00a0}><span className=\"gap:8px\" /></Style\u{00a0}></div>;",
        "const x = <Style\u{00a0}{...p}><span className=\"gap:8px\" /></Style\u{00a0}>;",
        r#"const x = <Panel<string> STYLE="gap:8px" style="color:red" />;"#,
        r#"const x = <Panel STYLE="gap:8px" {...p} style="color:red" />;"#,
    ] {
        for file in ["a.tsx", "a.html", "a.txt"] {
            let (ok, text, css) = build_file(file, source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, r".gap\:8px{gap:8px;}", "{file}: {source:?}");
        }
    }
    let (ok, text, css) = build_file(
        "a.html",
        r#"<STYLE>color:red</STYLE><span STYLE="color:blue" class="gap:8px"></span>"#,
    );
    assert!(ok, "{text}");
    assert_eq!(css, r".gap\:8px{gap:8px;}");
}

#[test]
fn html_unquoted_values_with_braces_do_not_prove_jsx() {
    for value in ["prefix{...opts}", "{...opts}"] {
        let source = format!(
            "<div style\u{00a0}=\"color:green\" data-template={value} class=\"gap:8px\"></div>"
        );
        for file in ["a.tsx", "a.html", "a.txt"] {
            let (ok, text, css) = build_file(file, &source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, r".gap\:8px{gap:8px;}.color\:green{color:green;}");
        }
    }
}

#[test]
fn direct_spread_proof_respects_unquoted_html_attribute_values() {
    for source in [
        r#"<div data-template=prefix?{...opts} STYLE="color:red" class="gap:8px"></div>"#,
        r#"<STYLE data-template=prefix?{...opts}>color:red</STYLE><p class="gap:8px"></p>"#,
    ] {
        for file in ["a.tsx", "a.html", "a.txt"] {
            let (ok, text, css) = build_file(file, source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, r".gap\:8px{gap:8px;}", "{file}: {source:?}");
        }
    }
}

#[test]
fn jsx_component_names_can_begin_with_a_dollar_underscore_or_unicode_letter() {
    for name in ["$Panel", "_Panel", "Überblick"] {
        for source in [
            format!(
                r#"const x = <div {{...p}}><{name} style="color:red" STYLE="gap:8px" /></div>;"#
            ),
            format!(r#"const x = <{name} {{...p}} style="color:red" STYLE="gap:8px" />;"#),
            format!(r#"const x = <{name}<Item> style="color:red" STYLE="gap:8px" />;"#),
        ] {
            for file in ["a.tsx", "a.html", "a.txt"] {
                let (ok, text, css) = build_file(file, &source);
                assert!(ok, "{file}: {text}");
                assert_eq!(css, r".gap\:8px{gap:8px;}", "{file}: {source:?}");
            }
        }
    }
}

#[test]
fn regex_after_control_parentheses_keeps_the_braced_style_value_opaque() {
    for condition in [
        "matches(input)",
        "matches(`abc`)",
        "matches(`abc ${input}`)",
        "matches(<Indicator />)",
    ] {
        let source = format!(
            r#"<div {{...p}}><Panel
            style={{(function () {{ if ({condition}) /[}}]/.test(input) && warn(); return (count) / 2; }})() ?? "color:red"}}
            className="gap:8px" /></div>"#
        );
        for file in ["a.tsx", "a.html", "a.txt"] {
            let (ok, text, css) = build_file(file, &source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, r".gap\:8px{gap:8px;}", "{file}: {source:?}");
        }
    }
}

#[test]
fn svg_cdata_can_contain_literal_style_closers() {
    for source in [
        r#"<svg><script><![CDATA[/* <p> */]]></script><style><![CDATA[.x{content:"</style> color:red"}]]></style></svg><p class="gap:8px"></p>"#,
        r#"<svg><foreignObject><!-- </foreignObject><p>Text</p> --></foreignObject><style><![CDATA[.x{content:"</style> color:red"}]]></style></svg><p class="gap:8px"></p>"#,
        r#"<svg><foreignObject><![CDATA[</foreignObject><p>Text</p>]]></foreignObject><style><![CDATA[.x{content:"</style> color:red"}]]></style></svg><p class="gap:8px"></p>"#,
        r#"<svg><style><![CDATA[.sample::before {content:"</style> color:red";}]]></style></svg><p class="gap:8px"></p>"#,
        r#"<svg><foreignObject><svg><style><![CDATA[.sample::before {content:"</style> color:red";}]]></style></svg></foreignObject></svg><p class="gap:8px"></p>"#,
        r#"<svg><foreignObject><ul><li>First</ul></foreignObject><style><![CDATA[.x{content:"</style> color:red";}]]></style></svg><p class="gap:8px"></p>"#,
        r#"<svg><svg></svg><style><![CDATA[.x{content:"</style> color:red";}]]></style></svg><p class="gap:8px"></p>"#,
        r#"<svg><![CDATA[<div> gap:8px </div>]]><style><![CDATA[.x{content:"</style> color:red";}]]></style></svg>"#,
        r#"<svg><!-- <div>Example</div> --><style><!-- .x{content:"</style> color:red";} --></style></svg><p class="gap:8px"></p>"#,
    ] {
        for file in ["a.tsx", "a.html", "a.txt"] {
            let (ok, text, css) = build_file(file, source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, r".gap\:8px{gap:8px;}", "{file}: {source:?}");
        }
    }
    for source in [
        r#"<style><![CDATA[</style><p class="gap:8px"></p>"#,
        r#"<svg><foreignObject><style><![CDATA[</style><p class="gap:8px"></p></foreignObject></svg>"#,
        r#"<svg><g><p></p><style><![CDATA[</style><p class="gap:8px"></p>"#,
        r#"<svg><style /><p class="gap:8px"></p></style></svg>"#,
        r#"<svg><foreignObject><ul><li>First</ul></foreignObject></svg><style>.marker::before {content:"<![CDATA["}</style><div class="gap:8px"></div>"#,
    ] {
        let (ok, text, css) = build_file("a.html", source);
        assert!(ok, "{text}");
        assert_eq!(css, r".gap\:8px{gap:8px;}", "{source:?}");
    }
}

#[test]
fn jsx_header_comments_do_not_create_assignments() {
    for source in [
        r#"const x = <Panel /* fallback=auto */ {...props} STYLE="gap:8px" style="color:red" />;"#,
        "const x = <Panel // fallback=auto\u{2028} {...props} STYLE=\"gap:8px\" style=\"color:red\" />;",
        r#"const x = <Panel {...props} /* fallback=auto */ STYLE="gap:8px" style="color:red" />;"#,
    ] {
        for file in ["a.tsx", "a.html", "a.txt"] {
            let (ok, text, css) = build_file(file, source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, r".gap\:8px{gap:8px;}", "{file}: {source:?}");
        }
    }
}

#[test]
fn private_methods_named_like_control_keywords_preserve_division() {
    let source = r#"class C { #if(input: string) { return 4; } render() {
        return <Panel {...p} style={(this.#if(input) / (/[}]/.test(input) ? 1 : 2)) ?? "color:red"} className="gap:8px" />;
    } }"#;
    for file in ["a.tsx", "a.html", "a.txt"] {
        let (ok, text, css) = build_file(file, source);
        assert!(ok, "{file}: {text}");
        assert_eq!(css, r".gap\:8px{gap:8px;}", "{file}: {source:?}");
    }
}

#[test]
fn jsx_raw_tag_boundaries_respect_child_expressions() {
    for source in [
        r#"const x = <C style={fn(<script>{ "</script> color:red" }</script>)}
 className="gap:8px" />;"#,
        r#"const x = <C style={fn(<style>{ "</style> color:red" }</style>)}
 className="gap:8px" />;"#,
        r#"const x = <C node={<style>{ "</style> color:red" }</style>} className="gap:8px" />;"#,
        r#"const x = <C node={<style/>} className="gap:8px" />; const y = "</style>";"#,
        r#"const x = <style {...props}/>; const y="gap:8px"; const z="</style>";"#,
        r#"const x = <style {/* forwarded */ ...props}/>; const y="gap:8px"; const z="</style>";"#,
        r#"const x = <style {...props}>{"</style> color:red"}</style>; const y="gap:8px";"#,
    ] {
        let (ok, text, css) = build_file("a.tsx", source);
        assert!(ok, "{source}: {text}");
        assert_eq!(css, r".gap\:8px{gap:8px;}", "{source}");
    }
}

#[test]
fn member_names_do_not_turn_division_into_a_regex() {
    for source in [
        r#"const x = <><C style={metrics.in / 2 + "color:red"} className="gap:8px" /><p/></>;"#,
        r#"const x = <><C style={metrics?. /* comment */ of / 2 + "color:red"} className="gap:8px" /><p/></>;"#,
        r#"const x = <C style={{ .../[}]/.exec(value), color: "color:red" }} className="gap:8px" />;"#,
        r#"const x = <C style={key in /[}]/.exec(value) + "color:red"} className="gap:8px" />;"#,
    ] {
        let (ok, text, css) = build_file("a.tsx", source);
        assert!(ok, "{source}: {text}");
        assert_eq!(css, r".gap\:8px{gap:8px;}", "{source}");
    }
}

#[test]
fn a_decimal_point_does_not_qualify_the_following_keyword() {
    for source in [
        r#"const x = <C node={1. in /[}]/ && 3 > 2} style="color:green" className="gap:8px" />;"#,
        r#"const x = <C node={1_000. /* point */ in /[}]/ && 3 > 2} style="color:green" className="gap:8px" />;"#,
        r#"const x = <C style={1..in / 2 + "color:red"} className="gap:8px" />;"#,
        r#"const x = <C style={0x1.in / 2 + "color:red"} className="gap:8px" />;"#,
        r#"const x = <C style={1 .in / 2 + "color:red"} className="gap:8px" />;"#,
    ] {
        let (ok, text, css) = build_file("a.tsx", source);
        assert!(ok, "{source}: {text}");
        assert_eq!(css, r".gap\:8px{gap:8px;}", "{source}");
    }
}

#[test]
fn source_line_continuations_keep_the_style_fragment_bounded() {
    for newline in ["\n", "\r\n"] {
        let source = format!(
            "const x = `${{\"prefix\\{newline}<style>\" + \"gap:8px\"}} suffix`; \
             const y = \"width:17px\";"
        );
        let (ok, text, css) = build_file("a.tsx", &source);
        assert!(ok, "{text}");
        assert!(css.contains(r".gap\:8px{gap:8px;}"), "{css}");
        assert!(css.contains(r".width\:17px{width:17px;}"), "{css}");
        assert_eq!(css.matches('{').count(), 2, "{css}");
    }
}

#[test]
fn ambiguous_style_ends_at_the_source_quote_in_every_input() {
    use grimoire_css_lib::{
        build_in_memory,
        config::{ConfigInMemory, ConfigInMemoryEntry},
    };

    let source = r#"<div>{"<style>.x{content:" + "; gap:8px ; /*" + "*/}</style>"}</div>"#;
    for name in ["a.html", "a.tsx", "a.txt"] {
        let (ok, text, css) = build_file(name, source);
        assert!(ok, "{name}: {text}");
        assert_eq!(css, r".gap\:8px{gap:8px;}", "{name}");
    }

    let output = build_in_memory(&ConfigInMemory {
        css_tokens: Default::default(),
        tokens: Default::default(),
        names: Default::default(),
        projects: vec![ConfigInMemoryEntry {
            name: "unnamed".into(),
            content: vec![source.into()],
        }],
        variables: None,
        scrolls: None,
        custom_animations: Default::default(),
        browserslist_content: None,
    })
    .unwrap();
    assert_eq!(output.len(), 1);
    assert_eq!(output[0].content, r".gap\:8px{gap:8px}");
}

#[test]
fn ambient_area_clause_remains_one_spell() {
    let (ok, text, css) = build_file("a.html", "<div>md__{:hover}color:red</div>");
    assert!(ok, "{text}");
    assert_eq!(
        css,
        r"@media (min-width: 768px){.md\_\_\{\:hover\}color\:red:hover{color:red;}}"
    );
}

#[test]
fn outside_a_class_attribute_a_token_that_does_not_build_gives_a_warning() {
    // `all:publish` is a key of a package.json.
    let (ok, out, css) = build_file(
        "a.json",
        "{\"all:publish\": 1, \"width\": \"calc(100%-8px)\", \"a\": \"gap:8px\"}",
    );
    assert!(ok, "{out}");
    assert!(out.contains("warning:"), "{out}");
    assert!(
        out.contains("'all:publish' is outside a class attribute"),
        "{out}"
    );
    assert!(
        css.contains("{gap:8px;}") && !css.contains("publish"),
        "{css}"
    );
    // In a class attribute it stays an error.
    let (ok, out, _) = build_file("a.html", "<p class=\"all:publish\"></p>");
    assert!(!ok, "{out}");
}

#[test]
fn ambient_generation_errors_warn_and_explicit_uses_still_fail() {
    for raw in [
        "{:not()}color:red",
        "@media_(min-width:)__color:red",
        "badge:8px",
        "g-anim:not-a-grimoire-animation",
        "width:mfs(bad)",
    ] {
        let (ok, out, css) = build_file(
            "a.ts",
            &format!("const sample = '{raw}'; const kept = 'gap:8px';"),
        );
        assert!(ok, "{raw}: {out}");
        assert!(
            out.contains(&format!(
                "warning: a.ts:1:17: '{raw}' is outside a class attribute"
            )),
            "{out}"
        );
        assert_eq!(css, r".gap\:8px{gap:8px;}");

        let (ok, out, _) = build_file("a.html", &format!("<p class=\"{raw}\"></p>"));
        assert!(!ok, "{raw}: {out}");
    }
}

#[test]
fn ignored_style_does_not_reorder_rules_and_ambient_errors_do_not_hide_explicit_uses() {
    let root = tempdir().unwrap();
    let config = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(
        &config,
        r#"{"projects":[{"inputPaths":["before.html","page.html"],"output":"dist/styles.css"}]}"#,
    )
    .unwrap();
    let before = root.path().join("before.html");
    let page = root.path().join("page.html");
    fs::write(&before, r#"<p style = "padding-left:24px"></p>"#).unwrap();
    fs::write(&page, r#"<p class="padding:8px padding-left:24px"></p>"#).unwrap();
    let build = || {
        Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
            .current_dir(root.path())
            .arg("build")
            .output()
            .unwrap()
    };
    let output = build();
    assert!(output.status.success(), "{output:?}");
    let css = fs::read_to_string(root.path().join("dist/styles.css")).unwrap();
    assert_eq!(
        css,
        r".padding\:8px{padding:8px;}.padding-left\:24px{padding-left:24px;}"
    );

    fs::write(&before, r#"example: "{:not()}color:red""#).unwrap();
    fs::write(&page, r#"<p class="{:not()}color:red"></p>"#).unwrap();
    let output = build();
    assert!(!output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("page.html:1:11"),
        "{output:?}"
    );
}

#[test]
fn foreign_comments_keep_payload_spells_and_resume_at_the_html_boundary() {
    for (comment, expected) in [
        ("<!-->", r".gap\:8px{gap:8px;}"),
        ("<!--->", r".gap\:8px{gap:8px;}"),
        (
            "<!--color:blue-->",
            r".gap\:8px{gap:8px;}.color\:blue{color:blue;}",
        ),
        (
            "<!--color:blue--!>",
            r".gap\:8px{gap:8px;}.color\:blue{color:blue;}",
        ),
        (
            "<![CDATA[color:blue]]>",
            r".gap\:8px{gap:8px;}.color\:blue{color:blue;}",
        ),
    ] {
        let source = format!(
            r#"<svg><g>{comment}<style><![CDATA[.x{{content:"</style> color:red"}}]]></style></g></svg><p class="gap:8px"></p>"#
        );
        for file in ["a.html", "a.tsx", "a.txt"] {
            let (ok, text, css) = build_file(file, &source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, expected, "{file}: {source}");
        }
    }
}

#[test]
fn jsx_proof_owns_trivia_and_restores_the_outer_header() {
    for source in [
        r#"const x = <Panel style /*color:blue*/ = "color:red" className="gap:8px" {...p}/>;"#,
        r#"const x = <Panel child=<Inner /> style=/*color:blue*/ "color:red" className="gap:8px" {...p}/>;"#,
        r#"const x = <℘Panel<number> style=/*color:blue*/ "color:red" className="gap:8px"/>;"#,
        r#"<div style={ "unquoted><p>Text</p>
const x = <Panel style=/*color:blue*/ "color:red" className="gap:8px" {...p}/>;"#,
        r#"<div style={ `unquoted><p>Text</p>
const x = <Panel {...p} style=/*color:blue*/ "color:red" className="gap:8px"/>;"#,
    ] {
        for file in ["a.html", "a.tsx", "a.txt"] {
            let (ok, text, css) = build_file(file, source);
            assert!(ok, "{file}: {text}");
            assert_eq!(
                css, r".gap\:8px{gap:8px;}.color\:blue{color:blue;}",
                "{file}: {source}",
            );
        }
    }
}

#[test]
fn opaque_jsx_style_does_not_retain_its_descendant_headers() {
    let children = "<X/>\n".repeat(200_000);
    let source =
        format!(r#"const x = <Panel {{...p}} style={{<>{children}</>}} className="gap:8px"/>;"#);
    let (ok, text, css) = build_file("a.tsx", &source);
    assert!(ok, "{text}");
    assert_eq!(css, r".gap\:8px{gap:8px;}");
}

#[test]
fn closing_foreign_ancestors_restores_the_style_boundary() {
    for (source, expected) in [
        (
            r#"<!doctype html><math><annotation-xml></math><style><![CDATA[ </style> color:red ]]> <p class="gap:8px"></p>"#,
            r".gap\:8px{gap:8px;}.color\:red{color:red;}",
        ),
        (
            r#"<!doctype html><svg><foreignObject></svg><![CDATA[ ]><style>color:red</style>]]><p class="gap:8px"></p>"#,
            r".gap\:8px{gap:8px;}",
        ),
        (
            r#"<!doctype html><math><mrow><mtext></MROW><div></div><![CDATA[ ]><style>color:red</style>]]><p class="gap:8px"></p>"#,
            r".gap\:8px{gap:8px;}",
        ),
    ] {
        for file in ["a.html", "a.tsx", "a.txt"] {
            let (ok, text, css) = build_file(file, source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, expected, "{file}: {source}");
        }
    }
}

#[test]
fn ordinary_comments_preserve_spells_without_opening_markup() {
    for (source, expected) in [
        (
            r#"const x = `${typeof'foo <!-- ' }--><style>` + "gap:8px";"#,
            r".gap\:8px{gap:8px;}",
        ),
        (
            "<!-- Нейтральный текст --><!-- badge -->",
            ".badge{color:red;}",
        ),
        (
            r#"<!-- Нейтральный текст --><!-- class="gap:8px" -->"#,
            r".gap\:8px{gap:8px;}",
        ),
        (
            r#"<!--color:blue--><p class="gap:8px"></p>"#,
            r".gap\:8px{gap:8px;}.color\:blue{color:blue;}",
        ),
        (
            r#"<!-- <style> color:blue --!><p class="gap:8px"></p>"#,
            r".gap\:8px{gap:8px;}.color\:blue{color:blue;}",
        ),
        (
            r#"<div>Words "inside text <!-- <style> color:blue --><p class="gap:8px"></p></div>"#,
            r".gap\:8px{gap:8px;}.color\:blue{color:blue;}",
        ),
        ("<!-- color:blue--", r".color\:blue{color:blue;}"),
        (
            r#"const node = "<!-- <style>"; const next = "gap:8px";"#,
            r".gap\:8px{gap:8px;}",
        ),
        (
            r#"<!doctype html><![CDATA[ <style> color:blue <p class="gap:8px"></p>"#,
            r".gap\:8px{gap:8px;}.color\:blue{color:blue;}",
        ),
        (
            r#"<!doctype html><svg><g><div></div><![CDATA[ <style> color:blue <p class="gap:8px"></p>"#,
            r".gap\:8px{gap:8px;}.color\:blue{color:blue;}",
        ),
    ] {
        for file in ["a.html", "a.tsx", "a.txt"] {
            let (ok, text, css) = build_file(file, source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, expected, "{file}: {source}");
        }
    }
}

#[test]
fn source_grouping_and_jsx_events_keep_style_opaque() {
    for (source, expected) in [
        (
            r#"const C = (<div style="color:red" class="gap:8px" />);"#,
            r".gap\:8px{gap:8px;}",
        ),
        (
            "const C = (<X style=\u{feff}/*color:blue*/\u{feff}/* aside */ {\"color:red\"} {...p} class=\"gap:8px\" />);",
            r".gap\:8px{gap:8px;}.color\:blue{color:blue;}",
        ),
        (
            "const C = <style\u{feff}{/* x */...props}>color:red</style\u{feff}>; <p class=\"gap:8px\"></p>",
            r".gap\:8px{gap:8px;}",
        ),
        (
            r#"const C = f(<X style={"color:red"} {...p} class="gap:8px" />);"#,
            r".gap\:8px{gap:8px;}",
        ),
    ] {
        for file in ["a.html", "a.tsx", "a.txt"] {
            let (ok, text, css) = build_file(file, source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, expected, "{file}: {source}");
        }
    }
}

#[test]
fn html_scope_controls_style_after_foreign_recovery() {
    for (source, expected) in [
        (
            r#"<div><svg><g></div><![CDATA[ <style> color:blue <p class="gap:8px"></p>"#,
            r".gap\:8px{gap:8px;}.color\:blue{color:blue;}",
        ),
        (
            r#"<svg><foreignObject><p><button><div></div></button><![CDATA[ ]><style>color:red</style>]]><p class="gap:8px"></p>"#,
            r".gap\:8px{gap:8px;}",
        ),
    ] {
        for file in ["a.html", "a.tsx", "a.txt"] {
            let (ok, text, css) = build_file(file, source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, expected, "{file}: {source}");
        }
    }
}

#[test]
fn regex_and_namespaced_attributes_keep_their_source_boundaries() {
    for prefix in [
        "const re = /<!--/;",
        "if (ready(input)) /<!--/.test(input);",
        "call(/prefix<!-- suffix/);",
        "const re = /[</]!--/;",
        "const re = /prefix\\/<!--/;",
        "const x = value / count / length;",
    ] {
        let source = format!(
            "{prefix}\nconst html = \"<style>color:red</style>\";\n<p class=\"gap:8px\"></p>;"
        );
        for file in ["a.html", "a.tsx", "a.txt"] {
            let (ok, text, css) = build_file(file, &source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, r".gap\:8px{gap:8px;}", "{file}: {source}");
        }
    }
    for attribute in [
        r#"data : style={"color:red"}"#,
        r#"data : style="color:red""#,
    ] {
        let source = format!(r#"const X = <Panel {attribute} {{...props}} class="gap:8px"/>;"#);
        for file in ["a.html", "a.tsx", "a.txt"] {
            let (ok, text, css) = build_file(file, &source);
            assert!(ok, "{file}: {text}");
            assert_eq!(
                css, r".gap\:8px{gap:8px;}.color\:red{color:red;}",
                "{file}: {source}"
            );
        }
    }
}

#[test]
fn regex_ownership_continues_across_lines_and_completed_markup() {
    for (source, expected) in [
        (
            "const n = 6\n / \"<style>color:blue</style>\".length;\n<p class=\"gap:8px\"></p>;",
            r".gap\:8px{gap:8px;}",
        ),
        (
            "const n = 6\u{2028} / \"<style>color:blue</style>\".length;\n<p class=\"gap:8px\"></p>;",
            r".gap\:8px{gap:8px;}",
        ),
        (
            "const n =\n /<style>color:blue<\\/style>/;\n<p class=\"gap:8px\"></p>;",
            r".gap\:8px{gap:8px;}.color\:blue{color:blue;}",
        ),
        (
            "if (ready(<Div/>)) /<!--/.test(input);\nconst html = \"<style>color:red</style>\";\n<p class=\"gap:8px\"></p>;",
            r".gap\:8px{gap:8px;}",
        ),
        (
            "const ui = <Div {...props}></Div>; const re = /<!--/;\nconst html = \"<style>color:red</style>\";\n<p class=\"gap:8px\"></p>;",
            r".gap\:8px{gap:8px;}",
        ),
    ] {
        for file in ["a.html", "a.tsx", "a.txt", "a.js"] {
            let (ok, text, css) = build_file(file, source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, expected, "{file}: {source}");
        }
    }
}

#[test]
fn malformed_source_quote_recovers_at_the_same_line_boundary_as_discovery() {
    let tail = "const re = /<!--/;\nconst html = \"<style>color:red</style>\";\n<p class=\"gap:8px\"></p>;";
    for ending in ["\n", "\r", "\r\n"] {
        let source = format!("const a = \"oops{ending}{tail}");
        for file in ["a.html", "a.tsx", "a.txt"] {
            let (ok, text, css) = build_file(file, &source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, r".gap\:8px{gap:8px;}", "{file}: {source}");
        }
    }
}

#[test]
fn failed_regex_before_script_does_not_hide_the_scripts_first_regex() {
    let source = r#"/[<script>const re=/<style>/;const x="gap:8px";</script>"#;
    for file in ["a.html", "a.tsx", "a.txt", "a.odd"] {
        let (ok, text, css) = build_file(file, source);
        assert!(ok, "{file}: {text}");
        assert_eq!(css, r".gap\:8px{gap:8px;}", "{file}");
    }
}

#[test]
fn confirmed_markup_does_not_change_the_surrounding_control_expression() {
    let tail = r#"/<!--/.test(input);
const html = "<style>color:red</style>";
<p class="gap:8px"></p>;"#;
    for head in [
        "if (ready(<style>hello ( </style>))",
        "if (ready(<style>hello ( ) </style>))",
        "if (ready(<Panel {...p} prop={x => (<X/>)}/>))",
        "if (ready(<Panel {...p} prop={x => <X/>}/>))",
    ] {
        let source = format!("{head}\n{tail}");
        for file in ["a.html", "a.tsx", "a.txt"] {
            let (ok, text, css) = build_file(file, &source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, r".gap\:8px{gap:8px;}", "{file}: {source}");
        }
    }
}

#[test]
fn declaration_comments_are_discovered_as_source_text() {
    for source in [
        r#"function f<T /* style="color:blue" */>() {}
const t = "gap:8px";"#,
        r#"function f<T extends /* style="color:blue" */ string>() {}
const t = "gap:8px";"#,
    ] {
        for file in ["a.html", "a.tsx", "a.txt", "a.odd"] {
            let (ok, text, css) = build_file(file, source);
            assert!(ok, "{file}: {text}");
            assert_eq!(
                css, r".gap\:8px{gap:8px;}.color\:blue{color:blue;}",
                "{file}: {source}"
            );
        }
    }
}

#[test]
fn declaration_type_rhs_does_not_hide_a_separate_style_attribute() {
    for header in [
        r#"function f<T extends U style="color:red">"#,
        r#"function f<T = U style="color:red">"#,
        r#"function f<T extends U = V style="color:red">"#,
        r#"function f<T extends {x: U} style='color:red'>"#,
        r#"function f<T = (U | V) style="color:red">"#,
        r#"function f<T = "x" style="color:red">"#,
        r#"function f<T = Namespace.keyof style="color:red">"#,
        r#"function f<T extends Namespace.is style="color:red">"#,
        r#"function f<T extends U /* aside */ style="color:red">"#,
        "function f<T = U\u{00a0} style=\"color:red\">",
    ] {
        let source = format!("{header}(){{}} <p class=\"gap:8px\"></p>");
        for file in ["a.html", "a.tsx", "a.txt", "a.odd"] {
            let (ok, text, css) = build_file(file, &source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, r".gap\:8px{gap:8px;}", "{file}: {source}");
        }
    }
}

#[test]
fn declaration_type_rhs_preserves_nested_types_strings_and_comments() {
    for parameter in [
        r#"T extends U = "color:blue""#,
        r#"T extends style = style, X = "color:blue""#,
        r#"T = Namespace.keyof, X = "color:blue""#,
        r#"T = typeof import("pkg").Value["style"], X = "color:blue""#,
        r#"T = Box<"style='color:blue'">"#,
        r#"T extends { style: "color:blue" }"#,
        r#"T = { [K in keyof U]: "color:blue" }"#,
        r#"T = (x: U) => x is V, X = "color:blue""#,
        r#"T = abstract new (x: U) => V, X = "color:blue""#,
        r#"T extends keyof typeof value, X = "color:blue""#,
        r#"T = readonly [U, V][0], X = "color:blue""#,
        r#"T = U extends infer V ? V : never, X = "color:blue""#,
        r#"T = unique symbol, X = "color:blue""#,
        r#"T = U /* style="color:blue" */"#,
        r#"T = `style="color:blue"`"#,
    ] {
        let source = format!(
            "function f<{parameter}>() {{}}\n/<!--/.test(input);\nconst html = \"<style>color:red</style>\";\nconst x = \"gap:8px\";"
        );
        for file in ["a.html", "a.tsx", "a.txt", "a.odd"] {
            let (ok, text, css) = build_file(file, &source);
            assert!(ok, "{file}: {text}");
            assert_eq!(
                css, r".gap\:8px{gap:8px;}.color\:blue{color:blue;}",
                "{file}: {source}"
            );
        }
    }
}

#[test]
fn declaration_prefix_owns_the_angle_through_its_header() {
    for (source, expected) in [
        (
            r#"function f<T, p style="color:red">()</T,><p class="gap:8px"></p>"#,
            r".gap\:8px{gap:8px;}",
        ),
        (
            r#"function f<T extends {a: U, b: V}, X = "x">() { const a = "gap:8px"; }"#,
            r".gap\:8px{gap:8px;}",
        ),
        (
            r#"<!doctype html>
function f<style>()
.x { background:url(/foo); color:red }</style><p class="gap:8px"></p>"#,
            r".background\:url\(\/foo\){background:url(/foo);}.gap\:8px{gap:8px;}.color\:red{color:red;}",
        ),
        (
            r#"<!doctype html>
function f<style>()
.x { background:url(/foo<bar); color:red }</style><p class="gap:8px"></p>"#,
            r".background\:url\(\/foo\<bar\){background:url(/foo<bar);}.gap\:8px{gap:8px;}.color\:red{color:red;}",
        ),
        (
            r#"function f<style>() { --extra: ' ; color:red }</style><p class="gap:8px"></p>"#,
            r".gap\:8px{gap:8px;}.color\:red{color:red;}",
        ),
        (
            r#"class C<style>
{ color:red }
</style>
<p class="gap:8px"></p>"#,
            r".gap\:8px{gap:8px;}.color\:red{color:red;}",
        ),
        (
            r#"class C<style>
{ color:red }
<style> color:blue </style>
<p class="gap:8px"></p>"#,
            r".gap\:8px{gap:8px;}.color\:red{color:red;}",
        ),
        (
            r#"class C<style>
{ color:red }
<!-- </style> -->
<p class="gap:8px"></p>"#,
            r".gap\:8px{gap:8px;}.color\:red{color:red;}",
        ),
        (
            r#"class C<style>
{ color:red }
<style>color:blue</style>
<!-- end -->
<p class="gap:8px"></p>"#,
            r".gap\:8px{gap:8px;}.color\:red{color:red;}",
        ),
        (
            r#"function f<style>() { --extra: ' ; color:red }</style odd='end'><p class="gap:8px"></p>"#,
            r".gap\:8px{gap:8px;}.color\:red{color:red;}",
        ),
        (
            r#"class C extends Base<p style style="color:red">
{ }
</p>
<p class="gap:8px"></p>"#,
            r".gap\:8px{gap:8px;}",
        ),
        (
            r#"class C<p style="color:red">
{ }
</p>
<p class="gap:8px"></p>"#,
            r".gap\:8px{gap:8px;}",
        ),
        (
            r#"function f<p style="color:red">
()
</p>
<p class="gap:8px"></p>"#,
            r".gap\:8px{gap:8px;}",
        ),
        (
            r#"class C extends Base<p style="color:red">
{ }
</p>
<p class="gap:8px"></p>"#,
            r".gap\:8px{gap:8px;}",
        ),
    ] {
        for file in ["a.html", "a.tsx", "a.txt", "a.odd"] {
            let (ok, text, css) = build_file(file, source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, expected, "{file}: {source}");
        }
    }
}

#[test]
fn declaration_prefix_does_not_establish_a_foreign_namespace() {
    for source in [
        r#"function f<style>() { const spelling = "color:blue"; }
const t = "gap:8px";"#,
        r#"function f<style>() { const spelling = "color:blue"; }
const fake = "</style>"; /* </style> */
const t = "gap:8px";"#,
        r#"function f<style>() { const spelling = "color:blue"; }
const fake = "<!-- </style> -->";
const t = "gap:8px";"#,
        r#"function f<style>() { const spelling = "color:blue"; }
const fake = /[</style>]/; const escaped = 'it\'s </style>';
const t = "gap:8px";"#,
        r#"class C<style> { value = "color:blue" }
<style> color:red </style>;
<p class="gap:8px"></p>;"#,
        r#"class C extends Base<svg>(Base) { value = "color:blue"; }
const fake = "</svg>"; // </svg>
const t = "gap:8px";"#,
        r#"class C extends Base<svg>(Base) { value = "color:blue"; }
const fake = "<![CDATA[ ]]>";
const t = "gap:8px";"#,
        r#"class C extends Base<svg>(Base)<Other>() { value = "color:blue"; }
const fake = "</svg>";
const t = "gap:8px";"#,
    ] {
        for file in ["a.html", "a.tsx", "a.txt", "a.odd"] {
            let (ok, text, css) = build_file(file, source);
            assert!(ok, "{file}: {text}");
            assert_eq!(
                css, r".gap\:8px{gap:8px;}.color\:blue{color:blue;}",
                "{file}: {source}"
            );
        }
    }
    for (source, has_red) in [
        (
            r#"<!doctype html>
class C extends Base<svg>
( )
<![CDATA[><style>color:red</style>]]></svg><p class="gap:8px"></p>"#,
            false,
        ),
        (
            r#"<!doctype html>
class C extends Base<svg>
( )
<text>https://test.com <![CDATA[><style>color:red</style>]]></text></svg><p class="gap:8px"></p>"#,
            false,
        ),
        (
            r#"<!doctype html>
class C extends Base<svg>
( )
https://test.com <text><![CDATA[><style>color:red</style>]]></text></svg><p class="gap:8px"></p>"#,
            true,
        ),
        (
            r#"<!doctype html>
class C extends Base<math>
( )
<mrow><mrow>https://test.com <![CDATA[><style>color:red</style>]]></mrow></mrow></math><p class="gap:8px"></p>"#,
            false,
        ),
        (
            r#"<!doctype html>
class C extends Base<svg>
( )
<foreignObject><p>text</p> https://test.com <![CDATA[><style>color:red</style>]]></foreignObject></svg><p class="gap:8px"></p>"#,
            false,
        ),
        (
            r#"class C extends Base<svg>
( )
<![CDATA[><style>color:red</style>]]><p class="gap:8px"></p>"#,
            false,
        ),
        (
            r#"class C extends Base<svg>
( )
it's <![CDATA[><style>color:red</style>]]></svg><p class="gap:8px"></p>"#,
            false,
        ),
        (
            r#"<!doctype html>
class C extends Base<math>
( )
<![CDATA[><style>color:red</style>]]></math><p class="gap:8px"></p>"#,
            false,
        ),
        (
            r#"<!doctype html>
class C extends Base<svg>
( )
<svg data-text="</svg>"></svg>
<!-- </svg> -->
<![CDATA[></svg><style>color:red</style>]]></svg><p class="gap:8px"></p>"#,
            false,
        ),
    ] {
        for file in ["a.html", "a.tsx", "a.txt", "a.odd"] {
            let (ok, text, css) = build_file(file, source);
            assert!(ok, "{file}: {text}");
            let expected = if has_red {
                r".gap\:8px{gap:8px;}.color\:red{color:red;}"
            } else {
                r".gap\:8px{gap:8px;}"
            };
            assert_eq!(css, expected, "{file}: {source}");
        }
    }
}

#[test]
fn confirmed_script_has_its_own_declaration_trivia_boundary() {
    let source = r#"<!doctype html>
class C<div> // <script type="text/typescript">function f<T>() {} /<style>/.test(input);</script>
</div><p class="gap:8px"></p>"#;
    for file in ["a.html", "a.tsx", "a.txt", "a.odd"] {
        let (ok, text, css) = build_file(file, source);
        assert!(ok, "{file}: {text}");
        assert_eq!(css, r".gap\:8px{gap:8px;}", "{file}");
    }
}

#[test]
fn regex_after_statement_blocks_and_division_after_values() {
    let tail = r#"const html = "<style>color:red</style>";
<p class="gap:8px"></p>;"#;
    for head in [
        "if (true) {}\n/<!--/.test(input);",
        "function f() {}\n/<!--/.test(input);",
        "class C {}\n/<!--/.test(input);",
        "class C<T> {}\n/<!--/.test(input);",
        "class C<T> extends Base<T> {}\n/<!--/.test(input);",
        "class C extends Mixin<Props>(Base) {}\n/<!--/.test(input);",
        "class C extends Base<{}> {}\n/<!--/.test(input);",
        "class C extends function baseFactory() { return Base; }() {}\n/<!--/.test(input);",
        "function f<T>() {}\n/<!--/.test(input);",
        "function f< T>() {}\n/<!--/.test(input);",
        "function f</* leading */ T>() {}\n/<!--/.test(input);",
        "function f<// leading\n T>() {}\n/<!--/.test(input);",
        "class C extends (lookup({base: Base})) {}\n/<!--/.test(input);",
        "class C extends class Base {} {}\n/<!--/.test(input);",
        "async function f() { for await (const item of items)\n/<!--/.test(input); }",
        "const n=1\nfunction f() {}\n/<!--/.test(input);",
        "const n=obj.new\nfunction f() {}\n/<!--/.test(input);",
        "const n=1 /*\n*/ function f() {}\n/<!--/.test(input);",
        "async function f() {}\n/<!--/.test(input);",
        "function* f() {}\n/<!--/.test(input);",
        "if (ready) { if (inner) {}\n/<!--/.test(input); }",
        "const obj = { nested: {} }\n/ \"<style>color:blue</style>\".length;",
        "const fnValue = function f() {}\n/ \"<style>color:blue</style>\".length;",
        "const cls = class C {}\n/ \"<style>color:blue</style>\".length;",
        "const cls = class extends base[list[0]] {}\n/ \"<style>color:blue</style>\".length;",
        "const value = new\nfunction f() {}\n/ \"<style>color:blue</style>\".length;",
        "const fnValue = (() => {})\n/ \"<style>color:blue</style>\".length;",
    ] {
        let source = format!("{head}\n{tail}");
        for file in ["a.html", "a.tsx", "a.txt"] {
            let (ok, text, css) = build_file(file, &source);
            assert!(ok, "{file}: {text}");
            assert_eq!(css, r".gap\:8px{gap:8px;}", "{file}: {source}");
        }
    }
}

#[test]
fn foreign_end_tag_reprocessing_keeps_the_special_html_barrier() {
    let source = r#"<!doctype html><body><svg><foreignObject><span><div><math><mrow></span></math><![CDATA[ ]><link rel=stylesheet href=dist/main.css><style>color:blue</style>]]><p class="gap:8px"></p>"#;
    for file in ["a.html", "a.tsx", "a.txt"] {
        let (ok, text, css) = build_file(file, source);
        assert!(ok, "{file}: {text}");
        assert_eq!(css, r".gap\:8px{gap:8px;}", "{file}: {source}");
    }
}
