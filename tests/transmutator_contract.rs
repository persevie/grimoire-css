use grimoire_css_lib::{
    GrimoireCssError,
    transmutator::{
        Transmutation, TransmuteOptions, TransmutedScroll, transmute_css, transmute_paths,
    },
};
use serde_json::json;
use std::fs;
use tempfile::tempdir;

#[test]
fn inline_api_is_typed_source_ordered_and_json_compatible() {
    let result = transmute_css(
        ".button { color: red; display: flex; color: red; } .card:hover { padding: 1rem; }",
        TransmuteOptions {
            with_oneliner: true,
        },
    )
    .unwrap();

    assert_eq!(
        result,
        Transmutation {
            scrolls: vec![
                TransmutedScroll {
                    name: "button".into(),
                    spells: vec!["display:flex".into(), "color:red".into()],
                    oneliner: Some("display:flex color:red".into()),
                },
                TransmutedScroll {
                    name: "card".into(),
                    spells: vec!["{:hover}padding:1rem".into()],
                    oneliner: Some("{:hover}padding:1rem".into()),
                },
            ],
        }
    );
    assert_eq!(
        serde_json::to_value(&result).unwrap(),
        json!({
            "scrolls": [
                {"name":"button","spells":["display:flex","color:red"],"oneliner":"display:flex color:red"},
                {"name":"card","spells":["{:hover}padding:1rem"],"oneliner":"{:hover}padding:1rem"}
            ]
        })
    );
}

#[test]
fn path_api_uses_explicit_root_and_stable_file_order() {
    let root = tempdir().unwrap();
    // Different properties keep this file-order fixture independent of the cascade.
    fs::write(root.path().join("b.css"), ".second { opacity: 0.5; }").unwrap();
    fs::write(root.path().join("a.css"), ".first { display: flex; }").unwrap();

    let first = transmute_paths(
        root.path(),
        &["*.css".to_string()],
        TransmuteOptions::default(),
    )
    .unwrap();
    let second = transmute_paths(
        root.path(),
        &["*.css".to_string()],
        TransmuteOptions::default(),
    )
    .unwrap();

    assert_eq!(first, second);
    assert_eq!(
        first
            .scrolls
            .iter()
            .map(|scroll| scroll.name.as_str())
            .collect::<Vec<_>>(),
        ["first", "second"]
    );
    assert!(first.scrolls.iter().all(|scroll| scroll.oneliner.is_none()));
}

#[test]
fn path_api_treats_glob_metacharacters_in_root_as_literal_path_characters() {
    let parent = tempdir().unwrap();
    let root = parent.path().join(if cfg!(windows) {
        "project[x]-literal"
    } else {
        "project[x]-with-?-literal"
    });
    fs::create_dir(&root).unwrap();
    fs::write(root.join("input.css"), ".rooted { display: grid; }").unwrap();

    let result =
        transmute_paths(&root, &["*.css".to_string()], TransmuteOptions::default()).unwrap();

    assert_eq!(result.scrolls[0].name, "rooted");
    assert_eq!(result.scrolls[0].spells, ["display:grid"]);
}

#[test]
fn empty_content_and_unmatched_paths_keep_domain_errors() {
    assert!(matches!(
        transmute_css("/* nothing */", TransmuteOptions::default()),
        Err(GrimoireCssError::InvalidInput(_))
    ));

    let root = tempdir().unwrap();
    assert!(matches!(
        transmute_paths(
            root.path(),
            &["missing/*.css".to_string()],
            TransmuteOptions::default()
        ),
        Err(GrimoireCssError::InvalidPath(_))
    ));
    assert!(matches!(
        transmute_paths(
            root.path(),
            &["../outside.css".to_string()],
            TransmuteOptions::default()
        ),
        Err(GrimoireCssError::InvalidPath(_))
    ));
}

#[test]
fn invalid_css_and_already_grimoire_spell_classes_produce_no_fake_scrolls() {
    assert!(matches!(
        transmute_css(".broken { color:", TransmuteOptions::default()),
        Err(GrimoireCssError::InvalidInput(_))
    ));
    assert!(matches!(
        transmute_css(
            r#".display\:flex { color: red; }"#,
            TransmuteOptions::default()
        ),
        Err(GrimoireCssError::InvalidInput(_))
    ));
}

#[test]
fn final_declaration_does_not_require_a_trailing_semicolon() {
    let result = transmute_css(
        ".card { color: red; display: flex }",
        TransmuteOptions::default(),
    )
    .unwrap();

    assert_eq!(result.scrolls[0].spells, ["color:red", "display:flex"]);
}

#[test]
fn malformed_trailing_rule_cannot_return_a_partial_success() {
    for css in [
        ".valid { color: red; } .broken { display:",
        ".valid { color: red; } .broken { background: url(foo\"bar); }",
        ".valid { color: red; } .broken color: blue;",
        ".valid { color: red; } @media (min-width: 1px); .later { display: block; }",
        "@media (min-width: 1px) { .valid { color: red; } .broken color: blue; }",
        ".valid { color: red; } @supports (display: grid) { .broken { color red; } }",
        ".valid { color: red; } @layer utilities { .broken { color red; } }",
        ".valid { color: red; } @keyframes spin { from { opacity 0; } }",
    ] {
        assert!(matches!(
            transmute_css(css, TransmuteOptions::default()),
            Err(GrimoireCssError::InvalidInput(_))
        ));
    }
}

#[test]
fn malformed_declarations_cannot_return_a_partial_success() {
    for css in [
        ".valid { color red; display: block; }",
        ".valid { color: ; display: block; }",
        ".valid { color: red; broken; display: block; }",
        "@media (min-width: 1px) { .valid { color red; display: block; } }",
    ] {
        assert!(
            matches!(
                transmute_css(css, TransmuteOptions::default()),
                Err(GrimoireCssError::InvalidInput(_))
            ),
            "malformed declaration list must reject the complete input: {css}"
        );
    }
}

#[test]
fn malformed_selectors_cannot_produce_plausible_scrolls() {
    for css in [
        ".a,,.b { color: red; }",
        ".a > { color: red; }",
        ", .a { color: red; }",
        ".a[foo=] { color: red; }",
        "& .a { color: red; }",
        ".a & { color: red; }",
        ".a:is(&) { color: red; }",
    ] {
        assert!(
            matches!(
                transmute_css(css, TransmuteOptions::default()),
                Err(GrimoireCssError::InvalidInput(_))
            ),
            "malformed selector list must reject the complete input: {css}"
        );
    }
}

#[test]
fn malformed_media_queries_cannot_produce_plausible_spells() {
    for css in [
        "@media { .a { color: red; } }",
        "@media (min-width:) { .a { color: red; } }",
    ] {
        assert!(
            matches!(
                transmute_css(css, TransmuteOptions::default()),
                Err(GrimoireCssError::InvalidInput(_))
            ),
            "malformed media query must reject the complete input: {css}"
        );
    }
}

#[test]
fn migration_preserves_simple_media_and_child_class_selectors() {
    let media = transmute_css(
        "@media (min-width: 768px) { .card:hover { color: red; } }",
        TransmuteOptions::default(),
    )
    .unwrap();
    assert_eq!(
        media.scrolls[0].spells,
        ["(min-width:_768px)__{:hover}color:red"]
    );

    let uppercase_media = transmute_css(
        "@MEDIA print { .print-only { color: black; } }",
        TransmuteOptions::default(),
    )
    .unwrap();
    assert_eq!(uppercase_media.scrolls[0].spells, ["print__color:black"]);

    let media_list = transmute_css(
        "@media print, screen and (min-width: 768px) { .card { color: red; } }",
        TransmuteOptions::default(),
    )
    .unwrap();
    assert_eq!(
        media_list.scrolls[0].spells,
        ["print,_screen_and_(min-width:_768px)__color:red"]
    );

    let selector = transmute_css(
        r#".menu > .item::before { content: "x"; display: block; }"#,
        TransmuteOptions::default(),
    )
    .unwrap();
    assert_eq!(selector.scrolls[0].name, "menu");
    assert_eq!(
        selector.scrolls[0].spells,
        [
            r#"{_>_.item::before}content:"x""#,
            "{_>_.item::before}display:block"
        ]
    );
}

#[test]
fn file_mode_uses_css_tokens_for_comments_and_matches_inline_strings() {
    let root = tempdir().unwrap();
    let css = r#"
        @media /* ignored */ (min-width: 768px) {
            .card {
                color: red /* ignored */;
                /* ignored */ display: flex;
                padding: 1rem /* ignored */
            }
        }
        .label::before { content: "/* keep me */"; }
    "#;
    fs::write(root.path().join("styles.css"), css).unwrap();
    let from_paths = transmute_paths(
        root.path(),
        &["styles.css".to_string()],
        TransmuteOptions::default(),
    )
    .unwrap();
    let inline = transmute_css(css, TransmuteOptions::default()).unwrap();
    assert_eq!(from_paths, inline);
    assert_eq!(
        from_paths,
        Transmutation {
            scrolls: vec![
                TransmutedScroll {
                    name: "card".into(),
                    spells: vec![
                        "(min-width:_768px)__color:red".into(),
                        "(min-width:_768px)__display:flex".into(),
                        "(min-width:_768px)__padding:1rem".into(),
                    ],
                    oneliner: None,
                },
                TransmutedScroll {
                    name: "label".into(),
                    spells: vec![r#"{::before}content:"/*_keep_me_*/""#.into()],
                    oneliner: None,
                },
            ],
        }
    );
}

#[test]
fn migration_preserves_compound_and_descendant_selectors() {
    for (css, name, expected) in [
        (".card.active { color: red; }", "card", "{.active}color:red"),
        (".card .child { color: red; }", "card", "{_.child}color:red"),
        (
            ".menu > .item::before { display: block; }",
            "menu",
            "{_>_.item::before}display:block",
        ),
    ] {
        let result = transmute_css(css, TransmuteOptions::default()).unwrap();
        assert_eq!(result.scrolls.len(), 1, "{css}");
        assert_eq!(result.scrolls[0].name, name);
        assert_eq!(result.scrolls[0].spells, [expected]);
    }
}

#[test]
fn migration_preserves_media_for_every_selector_and_nested_conditions() {
    let result = transmute_css(
        "@media print { .card, .other { color: red; } }",
        TransmuteOptions::default(),
    )
    .unwrap();
    for scroll in result.scrolls {
        assert_eq!(scroll.spells, ["print__color:red"]);
    }
    let result = transmute_css(
        "@media print { @media (min-width: 768px) { .card { color: red; } } }",
        TransmuteOptions::default(),
    )
    .unwrap();
    let spell = &result.scrolls[0].spells[0];
    assert!(spell.contains("print"), "{spell}");
    assert!(spell.contains("768px"), "{spell}");
}

#[test]
fn migration_writes_at_rules_as_an_area_chain() {
    let result = transmute_css(
        "@container (width >= 480px) { .a { row-gap: 1px; } } \
         @supports (display: grid) { @media (min-width: 768px) { .b { padding-top: 2px; } } } \
         @layer utilities { .c:hover { column-gap: 3px; } }",
        TransmuteOptions::default(),
    )
    .unwrap();
    let spells: Vec<_> = result
        .scrolls
        .iter()
        .map(|scroll| (scroll.name.as_str(), scroll.spells[0].as_str()))
        .collect();
    assert_eq!(
        spells,
        [
            ("a", "@container_(width_>=_480px)__row-gap:1px"),
            (
                "b",
                "(min-width:_768px)__@supports_(display:_grid)__padding-top:2px"
            ),
            ("c", "@layer_utilities__{:hover}column-gap:3px"),
        ]
    );
    for (_, spell) in spells {
        assert!(
            grimoire_css_lib::Spell::new(spell, &Default::default(), &None, (0, 0), None)
                .unwrap()
                .is_some(),
            "{spell}"
        );
    }
}

#[test]
fn migration_rejects_unsupported_rules_instead_of_returning_partial_css() {
    for rule in [
        "@font-face { font-family: x; src: url(x.woff2); }",
        "@keyframes spin { from { opacity: 0; } to { opacity: 1; } }",
        "@import 'theme.css';",
        "h1 { color: red; }",
    ] {
        let result = transmute_css(
            &format!(".card {{ color: red; }} {rule}"),
            TransmuteOptions::default(),
        );
        assert!(result.is_err(), "must not discard {rule}: {result:?}");
    }
}

#[test]
fn migration_preserves_token_boundaries_around_comments() {
    let result =
        transmute_css(".card { margin: 1px/**/2px; }", TransmuteOptions::default()).unwrap();
    assert_eq!(result.scrolls[0].spells, ["margin:1px/**/2px"]);
}

#[test]
fn a_run_of_whitespace_in_a_value_becomes_one_space() {
    let css = ".a { font-family: Menlo, Monaco,\n    Consolas; margin: 1px \t 2px;\r\n \
               content: \"a  b\"; animation-timeline: --a\\26  \t --b, --c\\26\r\nd; }";
    let result = transmute_css(css, TransmuteOptions::default()).unwrap();

    assert_eq!(
        result.scrolls[0].spells,
        [
            "font-family:Menlo,_Monaco,_Consolas",
            "margin:1px_2px",
            // A string keeps its spaces. The first space after an escape ends the escape.
            "content:\"a__b\"",
            "animation-timeline:--a\\26__--b,_--c\\26_d",
        ]
    );
}

#[test]
fn comments_between_selector_parts_do_not_create_descendant_combinators() {
    let result = transmute_css(
        ".card/**/.active { color: red; }",
        TransmuteOptions::default(),
    )
    .unwrap();
    assert_eq!(result.scrolls[0].spells, ["{.active}color:red"]);
}

#[test]
fn inline_migration_rejects_names_the_engine_cannot_invoke() {
    for css in [
        r#".a\:b {color:red}"#,
        r#".color\:red {background:blue} .a{margin:1px}"#,
        ".a__b {color:red}",
        ".foo\u{00a0}bar {color:red}",
        r".foo\a0 bar {color:red}",
        ".foo\u{2003}bar {color:red}",
        ".\u{00a0}foo {color:red}",
        ".foo\u{00a0} {color:red}",
    ] {
        let error = transmute_css(css, TransmuteOptions::default()).unwrap_err();
        assert!(error.to_string().contains("Scroll name"), "{error}");
    }
}

#[test]
fn migration_rejects_component_names_shadowed_by_its_own_scrolls() {
    for css in [
        ".color {color:red}",
        ".color {display:block} .card {color:red}",
    ] {
        let error = transmute_css(css, TransmuteOptions::default()).unwrap_err();
        assert!(
            error.to_string().contains("component/Scroll conflict"),
            "{error}"
        );
    }
}

#[test]
fn empty_custom_properties_are_valid_but_empty_normal_properties_are_not() {
    for css in [
        ".card {--empty:}",
        ".card {--empty: ;}",
        ".card {--empty:/**/;}",
    ] {
        let result = transmute_css(css, TransmuteOptions::default()).unwrap();
        assert_eq!(result.scrolls[0].spells, ["--empty:"]);
    }
    assert!(transmute_css(".card {color:}", TransmuteOptions::default()).is_err());
    assert!(transmute_css(".card {--:}", TransmuteOptions::default()).is_err());
}

#[test]
fn migration_rejects_cascade_dependencies_between_scrolls() {
    for css in [
        ".a{color:red}.b{color:blue}.a{color:green}",
        ".a{color:red}.b{color:blue}",
        ".a{margin:1px}.b{margin-left:2px}",
        ".a{margin-inline-start:1px}.b{margin-left:2px}",
        ".a{all:initial}.b{color:blue}",
        ".a{--tone:red}.b{--tone:blue}",
        ".a{COLOR:red}.b{color:blue}",
        ".a{word-wrap:normal}.b{overflow-wrap:anywhere}",
        ".a{border:none}.b{border-image-source:url(x.png)}",
        ".a{font:12px serif}.b{font-kerning:none}",
        ".a{color:red!important}.b{color:blue!important}",
        "@media print {.a{color:red}} .b{color:blue}",
        "@layer utilities {.b{color:blue}.a{color:red}}",
        "@layer first {.b.hot{color:red}} @layer second {.a{color:blue}}",
        "@layer first {.b.hot{color:red!important}} @layer second {.a{color:blue!important}}",
        "@supports (display:grid) {.a{color:red}.b{color:blue}}",
        "@container (width>1px) {.a{color:red}.b{color:blue}}",
        ".a .child{color:red}.b .child{color:blue}",
        ".a:hover{color:red}.b:focus{color:blue}",
    ] {
        let error = transmute_css(css, TransmuteOptions::default())
            .unwrap_err()
            .to_string();
        assert!(error.contains("CSS cascade conflict"), "{css}: {error}");
        assert!(error.contains(".a") && error.contains(".b"), "{error}");
        assert!(error.contains("shared.styles"), "{error}");
    }
}

#[test]
fn migration_accepts_scrolls_whose_properties_cannot_overlap() {
    for (first, second) in [
        ("border-radius:8px", "display:inline-block"),
        ("font:600 18px/1.3 serif", "color:red"),
        ("border:1px solid", "margin:0"),
        ("margin-inline:auto", "margin-block:1rem"),
        ("margin-inline-start:1px", "padding-left:1px"),
        ("inline-size:1rem", "min-width:0"),
        ("max-inline-size:72rem", "display:grid"),
        ("-webkit-transition:opacity .3s", "overflow:auto"),
        ("-webkit-border-radius:4px", "box-shadow:none"),
        ("inset:0", "z-index:1"),
        ("background:red", "color:blue"),
        ("flex:1", "order:2"),
        ("grid-area:main", "gap:1rem"),
        ("grid-row-start:1", "grid-column-end:2"),
        ("place-items:center", "display:grid"),
        ("text-decoration:underline", "letter-spacing:0"),
        ("list-style:none", "padding:0"),
        ("outline:0", "opacity:1"),
        ("border-start-start-radius:4px", "border-top:0"),
        ("border-block-start:1px solid", "border-top-left-radius:2px"),
        ("mask:none", "background-image:none"),
    ] {
        let css = format!(".a{{{first}}}.b{{{second}}}");
        let result = transmute_css(&css, TransmuteOptions::default())
            .unwrap_or_else(|error| panic!("{css}: {error}"));
        let scrolls = result
            .scrolls
            .iter()
            .map(|scroll| (scroll.name.as_str(), scroll.spells.len()))
            .collect::<Vec<_>>();
        assert_eq!(scrolls, [("a", 1), ("b", 1)], "{css}");
    }
}

#[test]
fn migration_rejects_shorthand_prefixed_logical_and_unknown_overlaps() {
    for (first, second) in [
        ("margin:0", "margin-left:1px"),
        ("margin-inline:auto", "margin-inline-start:1px"),
        ("margin-inline-start:1px", "margin-left:2px"),
        ("border:1px solid", "border-top-color:red"),
        ("border:1px solid", "border-image-width:2px"),
        ("border-radius:4px", "border-top-left-radius:2px"),
        ("-webkit-border-radius:4px", "border-top-left-radius:2px"),
        (
            "border-start-start-radius:4px",
            "border-top-left-radius:2px",
        ),
        ("border-inline-start-color:red", "border-left-color:blue"),
        ("border-block:1px solid", "border-bottom-width:2px"),
        ("border-block-start:1px solid", "border-left-color:red"),
        ("font:12px serif", "line-height:2"),
        ("font:12px serif", "font-variant-caps:small-caps"),
        ("-webkit-transition:opacity 1s", "transition-duration:2s"),
        ("-webkit-transition-duration:1s", "transition-duration:2s"),
        ("inset:0", "top:1px"),
        ("inset-block-start:0", "bottom:1px"),
        ("inline-size:1rem", "width:2rem"),
        ("max-block-size:1rem", "max-height:2rem"),
        ("scroll-margin-inline:1px", "scroll-margin-left:2px"),
        ("background:red", "background-color:blue"),
        ("flex:1", "flex-basis:0"),
        ("-webkit-flex:1", "flex-grow:2"),
        ("place-items:center", "justify-items:start"),
        ("grid:auto / 1fr", "grid-auto-flow:column"),
        ("grid-area:main", "grid-row-start:2"),
        ("text-decoration:underline", "text-decoration-thickness:2px"),
        ("text-align:center", "text-align-last:right"),
        ("list-style:none", "list-style-type:disc"),
        ("outline:0", "outline-color:red"),
        ("mask:none", "mask-border-mode:alpha"),
        ("mask-border:none", "mask-border-mode:alpha"),
        ("-webkit-mask-box-image:none", "mask-border-source:none"),
        ("-webkit-mask-composite:clear", "mask-composite:add"),
        ("animation-range:normal", "animation-range-end:cover"),
        ("all:initial", "border-radius:4px"),
        // A property that the parser does not know may set any property.
        ("columns:2", "color:red"),
        ("outline:0", "outline-offset:2px"),
    ] {
        let css = format!(".a{{{first}}}.b{{{second}}}");
        let error = transmute_css(&css, TransmuteOptions::default())
            .unwrap_err()
            .to_string();
        assert!(error.contains("CSS cascade conflict"), "{css}: {error}");
    }
}

#[test]
fn migration_rejects_reordering_inside_one_scroll() {
    for css in [
        "@media (min-width:900px) {.a{color:red}} .a{color:blue}",
        "@media (width>=900px) {.a{color:red}} @media (640px<=width<1024px) {.a{color:blue}}",
        "@supports (display:grid) {.a{color:red}} @media print {.a{color:blue}}",
        "@layer x{.a{color:red}} @layer y{.a{color:blue}} @layer x{.a{color:red}}",
        "@layer x{.a{color:red}} @media print{@layer y{.a{color:blue}}}",
    ] {
        let error = transmute_css(css, TransmuteOptions::default())
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("CSS cascade conflict") && error.contains("shared.styles"),
            "{css}: {error}"
        );
    }
}

#[test]
fn migration_rejects_anonymous_layers_instead_of_splitting_them() {
    let error = transmute_css(
        "@layer {.a{color:red;color:blue}}",
        TransmuteOptions::default(),
    )
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("anonymous") && error.contains("shared.styles"),
        "{error}"
    );
}

#[test]
fn migration_accepts_order_independent_scrolls_and_keeps_local_order() {
    for css in [
        ".a{color:red}.b{display:flex}",
        "@layer utilities {.a{color:red}.b{display:flex}}",
        ".a{color:red}.b:hover{color:blue}",
        ".a{color:red!important}.b{color:blue}",
        ".a{--Tone:red}.b{--tone:blue}",
        ".a{--tone:red}.b{color:var(--tone)}",
        ".a,.b{margin:1px;color:red}",
        ".a{color:red}.b{color:red}",
        ".a{color:red}.a{color:green}",
        ".a{margin:1px}.a{margin-left:2px}.a{margin:1px}",
        ".a{color:red} @media (min-width:900px){.a{color:blue}}",
        "@media (min-width:640px){.a{color:red}} @media (width>=900px){.a{color:blue}}",
        "@media print {.a{color:red}.a{color:blue}}",
        "@media screen {.a{color:red}} @media print {.a{color:blue}}",
        "@layer first {.a{color:red}} .b{color:blue}",
        "@layer x{.a{color:red}} @layer y{.a{color:blue}}",
    ] {
        assert!(
            transmute_css(css, TransmuteOptions::default()).is_ok(),
            "{css}"
        );
    }
}

#[test]
fn path_migration_checks_cascade_across_files() {
    let root = tempdir().unwrap();
    fs::write(root.path().join("a.css"), ".a{color:red}").unwrap();
    fs::write(root.path().join("b.css"), ".b{color:blue}").unwrap();
    let error =
        transmute_paths(root.path(), &["*.css".into()], TransmuteOptions::default()).unwrap_err();
    assert!(
        error.to_string().contains("CSS cascade conflict"),
        "{error}"
    );
}

#[test]
fn file_migration_rejects_urls_that_depend_on_the_source_directory() {
    let root = tempdir().unwrap();
    for value in [
        "url(./image.png)",
        "url('../image.png')",
        "url(\"image.png\")",
        "url(?version=1)",
        "url('')",
        "URL(image.png)",
        r"u\72l(image.png)",
        "image-set(\"image.png\" 1x)",
        "-webkit-image-set(url(image.png) 1x)",
        "image(\"image.png\", red)",
        "src(\"image.png\")",
        "src(var(--path))",
        "image-set(var(--images))",
    ] {
        fs::write(
            root.path().join("source.css"),
            format!(".card{{background-image:{value}}}"),
        )
        .unwrap();
        let error = transmute_paths(root.path(), &["source.css".into()], Default::default())
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("source.css") && error.contains("URL"),
            "{value}: {error}"
        );
        assert!(
            error.contains("root-relative") || error.contains("absolute"),
            "{error}"
        );
    }
}

#[test]
fn file_migration_accepts_urls_independent_of_the_source_directory() {
    let root = tempdir().unwrap();
    for value in [
        "url(/images/icon.png)",
        "url(//cdn.example/icon.png)",
        "url(https://example.test/icon.png)",
        "url(data:image/png;base64,AA==)",
        "url(#icon)",
        "image-set(\"/images/icon.png\" 1x type(\"image/png\"))",
        "src(\"/images/icon.png\")",
    ] {
        let css = format!(".card{{background-image:{value}}}");
        fs::write(root.path().join("source.css"), &css).unwrap();
        let result = transmute_paths(root.path(), &["source.css".into()], Default::default());
        assert_eq!(
            result.unwrap(),
            transmute_css(&css, Default::default()).unwrap(),
            "{value}"
        );
    }
    let css = r#".card::before{content:"url(image.png)"}"#;
    fs::write(root.path().join("source.css"), css).unwrap();
    assert!(transmute_paths(root.path(), &["source.css".into()], Default::default()).is_ok());
}

#[test]
fn standard_property_case_is_normalized_and_custom_property_case_is_preserved() {
    let result = transmute_css(
        ".card { COLOR: red; DiSpLaY: flex; --Primary: red; --primary: blue; }",
        TransmuteOptions::default(),
    )
    .unwrap();
    assert_eq!(
        result.scrolls[0].spells,
        [
            "color:red",
            "display:flex",
            "--Primary:red",
            "--primary:blue"
        ]
    );
}

#[test]
fn migration_rejects_custom_property_names_that_change_spell_components() {
    for source in [
        r".card{--foo\=bar:red;color:var(--foo\=bar)}",
        r".card{--foo\=bar:red}",
        r".card{--foo\ bar:red}",
        ".card{--foo__bar:red}",
        ".card{--цвет:red}",
    ] {
        let error = transmute_css(source, Default::default())
            .unwrap_err()
            .to_string();
        assert!(error.contains("custom property name"), "{source}: {error}");
        assert!(error.contains("shared.styles"), "{error}");
    }
}

#[test]
fn migration_accepts_reordered_rules_for_disjoint_subject_attributes() {
    let css = "@media (min-width:900px){.app [data-kind=alpha]{font-size:20px}} \
               @media (min-width:600px){.app [data-kind=beta]{font-size:14px}}";
    let result = transmute_css(css, TransmuteOptions::default()).unwrap();
    assert_eq!(result.scrolls.len(), 1);
    assert_eq!(result.scrolls[0].spells.len(), 2);
}

#[test]
fn migration_keeps_rejecting_selectors_that_can_share_a_subject() {
    for (first, second) in [
        (".app [data-kind=alpha]", ".app [data-kind=ALPHA i]"),
        (".app [data-kind=alpha] p", ".app [data-kind=beta] p"),
        (".app [data-kind^=alpha]", ".app [data-kind$=beta]"),
        (
            ".app :is([data-kind=alpha], p)",
            ".app :is([data-kind=beta], p)",
        ),
    ] {
        let css = format!(
            "@media (min-width:900px){{{first}{{font-size:20px}}}} \
                           @media (min-width:600px){{{second}{{font-size:14px}}}}"
        );
        let error = transmute_css(&css, TransmuteOptions::default()).unwrap_err();
        assert!(
            error.to_string().contains("CSS cascade conflict"),
            "{css}: {error}"
        );
    }
}

#[test]
fn migration_checks_gap_against_its_affected_properties() {
    let css = |other| {
        format!(
            "@media(min-width:900px){{.app{{gap:16px}}}} \
                               @media(min-width:600px){{.app{{{other}}}}}"
        )
    };
    assert!(transmute_css(&css("display:none"), Default::default()).is_ok());
    for other in [
        "row-gap:4px",
        "column-gap:4px",
        "grid-gap:4px",
        "grid-row-gap:4px",
        "all:initial",
    ] {
        let error = transmute_css(&css(other), Default::default()).unwrap_err();
        assert!(
            error.to_string().contains("CSS cascade conflict"),
            "{other}: {error}"
        );
    }
}

#[test]
fn migration_checks_animation_and_background_shorthand_families() {
    let css = |conditional, later| {
        format!(
            "@media(prefers-reduced-motion:reduce){{.app .dot{{{conditional}}}}} \
             .app .dot{{{later}}}"
        )
    };
    let independent = css("animation:none;opacity:1", "color:white;background:black");
    assert!(transmute_css(&independent, Default::default()).is_ok());

    for (conditional, later) in [
        ("animation:none", "animation-name:pulse"),
        ("animation:none", "animation-timeline:scroll()"),
        ("animation:none", "animation-range-start:entry"),
        ("animation:none", "all:initial"),
        ("background:black", "background-color:white"),
        ("background:black", "background-blend-mode:multiply"),
    ] {
        let input = css(conditional, later);
        let error = transmute_css(&input, Default::default()).unwrap_err();
        assert!(
            error.to_string().contains("CSS cascade conflict"),
            "{input}: {error}"
        );
    }
}

#[test]
fn migration_proves_disjoint_exact_and_suffix_attributes() {
    let css = |value| {
        format!(
            "@media(min-width:900px){{.app [data-kind$=-tile i]{{color:red}}}} \
                              @media(min-width:600px){{.app [data-kind={value}]{{color:blue}}}}"
        )
    };
    assert!(transmute_css(&css("panel"), Default::default()).is_ok());
    let error = transmute_css(&css("menu-TILE"), Default::default()).unwrap_err();
    assert!(
        error.to_string().contains("CSS cascade conflict"),
        "{error}"
    );
}

#[test]
fn migration_uses_emitted_max_width_order_for_overlapping_rules() {
    let css = |first, second| {
        format!(
            "/* retained source location */\n@media {first} {{.app{{color:red}}}} \
                                     @media {second} {{.app{{color:blue}}}}"
        )
    };
    for (first, second) in [
        ("(max-width:1023px)", "(max-width:767px)"),
        ("(max-width: 767px)", "(max-width:1023px)"),
    ] {
        assert!(transmute_css(&css(first, second), Default::default()).is_ok());
        let error = transmute_css(&css(second, first), Default::default()).unwrap_err();
        assert!(
            error.to_string().contains("CSS cascade conflict"),
            "{error}"
        );
    }
}

#[test]
fn migration_proves_disjoint_pixel_widths_and_keeps_overlap_checks() {
    let css = |first| {
        format!(
            "@media {first} {{.app{{color:red}}}} \
                              @media(min-width:1280px){{.app{{color:blue}}}}"
        )
    };
    assert!(transmute_css(&css("(max-width:375px)"), Default::default()).is_ok());
    for first in [
        "(max-width:1280px)",
        "(max-width:1279.999px)",
        "(max-width:375px), (min-width:1200px)",
        "not all and (max-width:375px)",
        "(max-width:90em)",
    ] {
        let error = transmute_css(&css(first), Default::default()).unwrap_err();
        assert!(
            error.to_string().contains("CSS cascade conflict"),
            "{first}: {error}"
        );
    }
}

#[test]
fn migration_checks_audited_shorthand_longhands() {
    let css =
        |first: &str, second: &str| format!("@media print{{.app{{{first}}}}} .app{{{second}}}");
    for (first, second) in [
        ("overflow:hidden", "background:white"),
        ("margin:0", "left:-20px"),
        ("padding:0", "left:-20px"),
        ("position:sticky", "border-color:black"),
        ("transition:none", "background:white"),
    ] {
        let input = css(first, second);
        assert!(transmute_css(&input, Default::default()).is_ok(), "{input}");
    }
    for side in ["top", "right", "bottom", "left"] {
        let shorthand = format!("border-{side}:1px solid black");
        assert!(transmute_css(&css(&shorthand, "left:-20px"), Default::default()).is_ok());
        for (property, value) in [("width", "3px"), ("style", "dashed"), ("color", "red")] {
            let longhand = format!("border-{side}-{property}:{value}");
            let input = css(&shorthand, &longhand);
            let error = transmute_css(&input, Default::default()).unwrap_err();
            assert!(
                error.to_string().contains("CSS cascade conflict"),
                "{input}: {error}"
            );
        }
    }
    for (first, second) in [
        ("overflow:hidden", "overflow-y:scroll"),
        ("margin:0", "margin-top:1px"),
        ("margin:0", "margin-right:1px"),
        ("margin:0", "margin-bottom:1px"),
        ("margin:0", "margin-left:1px"),
        ("margin:0", "margin-inline-start:1px"),
        ("margin:0", "all:initial"),
        ("padding:0", "padding-top:1px"),
        ("padding:0", "padding-right:1px"),
        ("padding:0", "padding-bottom:1px"),
        ("padding:0", "padding-left:1px"),
        ("padding:0", "padding-block-start:1px"),
        ("overflow:hidden", "overflow-inline:scroll"),
        ("border-color:black", "border-left-color:red"),
        ("border-color:black", "border-inline-start-color:red"),
        ("border-color:black", "border:1px solid red"),
        ("overflow:hidden", "all:initial"),
        ("transition:none", "transition-duration:1s"),
        ("transition:none", "transition-behavior:allow-discrete"),
    ] {
        let input = css(first, second);
        let error = transmute_css(&input, Default::default()).unwrap_err();
        assert!(
            error.to_string().contains("CSS cascade conflict"),
            "{input}: {error}"
        );
    }
}

#[test]
fn migration_proves_flat_width_conjunctions() {
    let css = |first, second| {
        format!("@media {first}{{.app{{color:red}}}} @media {second}{{.app{{color:blue}}}}")
    };
    let between = "(min-width:768px) and (max-width:1023px)";
    let narrow = "(max-width:767px)";
    assert!(transmute_css(&css(narrow, between), Default::default()).is_ok());
    for (first, second) in [
        ("(max-width:768px)", between),
        (narrow, "(min-width:768px) or (max-width:1023px)"),
        (narrow, "(min-width:768px) and (max-width:80em)"),
        (
            narrow,
            "not all and (min-width:768px) and (max-width:1023px)",
        ),
    ] {
        let input = css(first, second);
        let error = transmute_css(&input, Default::default()).unwrap_err();
        assert!(
            error.to_string().contains("CSS cascade conflict"),
            "{input}: {error}"
        );
    }
}

#[test]
fn migration_preserves_exclusive_motion_preferences() {
    let css = |first, second| {
        format!("@media {first}{{.app{{color:red}}}} @media {second}{{.app{{color:blue}}}}")
    };
    let reduced = "(prefers-reduced-motion:reduce)";
    let normal = "(prefers-reduced-motion:no-preference)";
    for second in [
        normal,
        "screen and (prefers-reduced-motion:NO-PREFERENCE) and (min-width:640px)",
    ] {
        assert!(transmute_css(&css(reduced, second), Default::default()).is_ok());
    }
    for second in [
        reduced,
        "(prefers-reduced-motion)",
        "not all and (prefers-reduced-motion:no-preference)",
        "(prefers-reduced-motion:no-preference), (prefers-reduced-motion:reduce)",
        "(prefers-reduced-motion:no-preference) or (color)",
    ] {
        let input = css(reduced, second);
        let error = transmute_css(&input, Default::default()).unwrap_err();
        assert!(
            error.to_string().contains("CSS cascade conflict"),
            "{input}: {error}"
        );
    }
}

#[test]
fn migration_uses_literal_screen_order_for_overlapping_rules() {
    let css = |first, second| {
        format!("@media {first}{{.app{{color:red}}}} @media {second}{{.app{{color:blue}}}}")
    };
    let narrow = "(max-width: 767px)";
    assert!(transmute_css(&css(narrow, "screen"), Default::default()).is_ok());
    for (first, second) in [("screen", narrow), (narrow, "screen and (color)")] {
        let input = css(first, second);
        let error = transmute_css(&input, Default::default()).unwrap_err();
        assert!(
            error.to_string().contains("CSS cascade conflict"),
            "{input}: {error}"
        );
    }
}
