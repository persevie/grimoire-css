//! Defects found while checking the full guide.
use grimoire_css_lib::{
    build_in_memory,
    config::{ConfigInMemory, ConfigInMemoryEntry},
};
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn project(classes: &str) -> tempfile::TempDir {
    let root = tempdir().unwrap();
    let config = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(
        root.path().join("index.html"),
        format!("<link rel=\"stylesheet\" href=\"dist/styles.css\"><p class=\"{classes}\">x</p>"),
    )
    .unwrap();
    fs::write(
        &config,
        r##"{
            "variables": {"brand": "#2563eb"},
            "scrolls": [
                {"name": "pad2", "spells": ["padding:$_$"]},
                {"name": "pm", "spells": ["padding:4px_$"]},
                {"name": "swap", "spells": ["margin:$2_$1"]},
                {"name": "ink", "spells": ["color:$brand", "border:1px_solid_$"]},
                {"name": "shade", "spells": ["box-shadow:0_0_$_rgba(0,_0,_0,_0.2)"]}
            ],
            "projects": [{"inputPaths": ["index.html"], "output": "dist/styles.css"}]
        }"##,
    )
    .unwrap();
    root
}

fn run(root: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    (
        output.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
    )
}

fn css(classes: &str) -> Result<String, String> {
    let root = project(classes);
    let (ok, output) = run(root.path(), &["build"]);
    if !ok {
        return Err(output);
    }
    Ok(fs::read_to_string(root.path().join("dist/styles.css")).unwrap())
}

// Every place of an argument in a scroll spell takes an argument.
#[test]
fn each_argument_place_of_a_scroll_spell_takes_an_argument() {
    for (classes, expected) in [
        ("pad2:3px_5px", "{padding:3px 5px;}"),
        ("pm:6px", "{padding:4px 6px;}"),
        ("swap:1px_2px", "{margin:2px 1px;}"),
        ("ink:red", "{color:#2563eb;}"),
        ("ink:red", "{border:1px solid red;}"),
        ("shade:8px", "{box-shadow:0 0 8px rgba(0, 0, 0, 0.2);}"),
    ] {
        let css = css(classes).unwrap_or_else(|error| panic!("{classes}: {error}"));
        assert!(css.contains(expected), "{classes}: {css}");
        assert!(!css.contains('$'), "{classes}: {css}");
    }
    // Too few arguments stop the build with the number the scroll needs.
    let error = css("pad2:3px").unwrap_err();
    assert!(error.contains("needs 2 argument(s)"), "{error}");
}

// A percent is a number or a number with %; an alpha with % stays an error.
#[test]
fn a_percent_amount_can_have_a_percent_sign() {
    for (with, without) in [
        ("g-lighten(#2563eb_10%)", "g-lighten(#2563eb_10)"),
        ("g-darken(#2563eb_10%)", "g-darken(#2563eb_10)"),
        ("g-saturate(#2563eb_10%)", "g-saturate(#2563eb_10)"),
        ("g-desaturate(#2563eb_10%)", "g-desaturate(#2563eb_10)"),
        ("g-mix(#000000_#ffffff_25%)", "g-mix(#000000_#ffffff_25)"),
        ("g-invert(#2563eb_50%)", "g-invert(#2563eb_50)"),
        ("g-scale-color(#2563eb_10%)", "g-scale-color(#2563eb_10)"),
    ] {
        let value = |function: &str| {
            let css = css(&format!("color:{function}"))
                .unwrap_or_else(|error| panic!("{function}: {error}"));
            css.split("{color:")
                .nth(1)
                .unwrap()
                .split(';')
                .next()
                .unwrap()
                .to_string()
        };
        assert_eq!(value(with), value(without), "{with}");
    }
    let error = css("color:g-rgba(#2563eb_50%)").unwrap_err();
    assert!(error.contains("g-rgba(color_alpha)"), "{error}");
}

#[test]
fn color_calls_compose_with_css_values() {
    for (spell, declaration) in [
        (
            "box-shadow:0_1px_3px_g-rgba(#124060_0.4)",
            "{box-shadow:0 1px 3px #12406066;}",
        ),
        (
            "background-image:linear-gradient(g-rgba(#124060_0.4)0%,g-rgba(#fedcba_0.6)_100%)",
            "{background-image:linear-gradient(#12406066 0%,#fedcba99 100%);}",
        ),
        (
            "color:var(--tint,g-rgba(#124060_0.4))_!important",
            "{color:var(--tint,#12406066) !important;}",
        ),
        (
            "color:g-rgba($brand_0.4)_!important",
            "{color:#2563eb66 !important;}",
        ),
        (
            "content:'g-rgba(#124060_0.4)'",
            "{content:'g-rgba(#124060 0.4)';}",
        ),
    ] {
        let root = project(spell);
        let (ok, build) = run(root.path(), &["build"]);
        assert!(ok, "{spell}: {build}");
        let css = fs::read_to_string(root.path().join("dist/styles.css")).unwrap();
        assert!(css.contains(declaration), "{spell}: {css}");
        let (ok, explained) = run(root.path(), &["explain", spell]);
        if cfg!(feature = "analyzer") {
            assert!(ok, "{spell}: {explained}");
            assert!(explained.contains(declaration), "{spell}: {explained}");
        } else {
            assert!(!ok, "{spell}: {explained}");
            assert!(
                explained.contains("'explain' needs a build with the analyzer feature"),
                "{explained}"
            );
        }
    }
}

#[test]
fn composite_color_errors_name_the_invalid_call() {
    let spell = "box-shadow:0_1px_3px_g-rgba(#124060_40%)";
    let root = project(spell);
    for args in [&["build"][..], &["explain", spell][..]] {
        let (ok, error) = run(root.path(), args);
        assert!(!ok, "{args:?}: {error}");
        if args[0] == "explain" && !cfg!(feature = "analyzer") {
            assert!(
                error.contains("'explain' needs a build with the analyzer feature"),
                "{error}"
            );
            continue;
        }
        assert!(error.contains("Expected: g-rgba(color_alpha)"), "{error}");
        assert!(error.contains("Got: 'g-rgba(#124060 40%)'"), "{error}");
    }
    assert!(!root.path().join("dist/styles.css").exists());
}

#[test]
fn in_memory_css_resolves_the_same_composite_color() {
    let outputs = build_in_memory(&ConfigInMemory {
        css_tokens: Default::default(),
        tokens: Default::default(),
        names: Default::default(),
        projects: vec![ConfigInMemoryEntry {
            name: "main".into(),
            content: vec![r#"<p class="box-shadow:0_1px_3px_g-rgba(#124060_0.4)">x</p>"#.into()],
        }],
        variables: None,
        scrolls: None,
        custom_animations: Default::default(),
        browserslist_content: None,
    })
    .unwrap();
    assert!(
        outputs[0]
            .content
            .contains("{box-shadow:0 1px 3px #12406066}")
    );
}

// Build and init reject an option they do not have, before any work.
#[test]
fn build_and_init_reject_unknown_options() {
    for args in [
        &["build", "--root", "elsewhere"][..],
        &["build", "--nosuch"][..],
        &["init", "--nosuch"][..],
    ] {
        let root = tempdir().unwrap();
        let (ok, output) = run(root.path(), args);
        assert!(!ok, "{args:?}: {output}");
        assert!(output.contains("Unknown option"), "{args:?}: {output}");
        assert!(
            fs::read_dir(root.path()).unwrap().next().is_none(),
            "{args:?} wrote files"
        );
    }
    let root = project("color:red");
    assert!(run(root.path(), &["build", "--optimize"]).0);
}
