//! `init --auto` writes the inputs it finds, `init` writes
//! none; both write the output and say what they wrote and what to do next.
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn grimoire(root: &Path, args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn config(root: &Path) -> serde_json::Value {
    serde_json::from_slice(&fs::read(root.join("grimoire/config/grimoire.config.json")).unwrap())
        .unwrap()
}

fn write(root: &Path, file: &str, content: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

#[test]
fn init_auto_in_a_folder_with_sources_writes_inputs_so_build_works_at_once() {
    let root = tempdir().unwrap();
    write(
        root.path(),
        "index.html",
        "<div class=\"display:flex\"></div>",
    );
    write(root.path(), "src/App.tsx", "<p className=\"color:red\" />");
    write(
        root.path(),
        "src/node_modules/pkg/App.tsx",
        "<p className=\"top:1px\" />",
    );
    write(
        root.path(),
        "src/.hidden/App.tsx",
        "<p className=\"top:2px\" />",
    );
    write(root.path(), ".hidden.html", "<p class=\"top:3px\"></p>");
    write(
        root.path(),
        "node_modules/pkg/index.html",
        "<i class=\"color:blue\"></i>",
    );
    write(root.path(), "styles.css", "a{}");
    write(root.path(), ".gitignore", "generated/\n");
    write(
        root.path(),
        "generated/page.html",
        "<i class=\"color:green\"></i>",
    );
    let out = grimoire(root.path(), &["init", "--auto"]);
    let project = &config(root.path())["projects"][0];
    assert_eq!(
        project["inputPaths"],
        serde_json::json!(["*.html", "src/**/*.tsx"])
    );
    assert_eq!(project["output"], "dist/styles.css");
    assert_eq!(project["excludeImplicitInputs"], true);
    assert!(out.contains("Inputs: *.html, src/**/*.tsx."), "{out}");
    // The reset file first, then the spells.
    assert!(
        out.contains("Output: dist/base.css (reset) and dist/styles.css. For HTML in the project root, add these links to <head> in order. <link rel=\"stylesheet\" href=\"dist/base.css\"> <link rel=\"stylesheet\" href=\"dist/styles.css\">"),
        "{out}"
    );
    assert!(out.contains("grimoire/AGENTS.md"), "{out}");
    assert!(!root.path().join(".browserslistrc").exists());
    grimoire(root.path(), &["build"]);
    let css = fs::read_to_string(root.path().join("dist/styles.css")).unwrap();
    for declaration in ["display:flex", "color:red"] {
        assert!(css.contains(declaration), "{declaration}: {css}");
    }
    for skipped in ["color:blue", "color:green", "top:1px", "top:2px", "top:3px"] {
        assert!(!css.contains(skipped), "{skipped}: {css}");
    }
}

#[test]
fn init_stylesheet_examples_resolve_from_root_and_nested_html() {
    let root = tempdir().unwrap();
    let root = root.path();
    let pages = [
        ("index.html", ""),
        ("articles/index.html", "../"),
        ("articles/guides/index.html", "../../"),
    ];
    let body = "<p class=\"color:red\">An article</p>";
    for (page, _) in pages {
        write(root, page, body);
    }

    let out = grimoire(root, &["init", "--auto"]);
    assert!(out.contains("Inputs: *.html, articles/**/*.html."), "{out}");
    assert!(
        out.contains(
            "For nested HTML, prefix both hrefs with ../ for each directory below the project root."
        ),
        "{out}"
    );
    let root_links = r#"<link rel="stylesheet" href="dist/base.css"> <link rel="stylesheet" href="dist/styles.css">"#;
    assert!(out.contains(root_links), "{out}");
    for (page, _) in pages {
        write(root, page, &format!("<head>{root_links}</head>{body}"));
    }
    let copied = grimoire(root, &["build"]);
    assert_eq!(
        copied
            .lines()
            .filter(|line| line.contains(" does not link dist/"))
            .count(),
        4,
        "{copied}"
    );
    for (page, prefix) in &pages[1..] {
        for css in ["base.css", "styles.css"] {
            assert!(
                copied.contains(&format!("{page} does not link dist/{css}. Add <link rel=\"stylesheet\" href=\"{prefix}dist/{css}\">")),
                "{copied}"
            );
        }
    }
    let before = ["dist/base.css", "dist/styles.css"].map(|css| fs::read(root.join(css)).unwrap());
    for (page, prefix) in pages {
        let links = root_links.replace("href=\"dist/", &format!("href=\"{prefix}dist/"));
        write(root, page, &format!("<head>{links}</head>{body}"));
    }
    let corrected = grimoire(root, &["build"]);
    assert!(
        corrected.contains("Checked: configured HTML inputs link to the CSS outputs."),
        "{corrected}"
    );
    let after = ["dist/base.css", "dist/styles.css"].map(|css| fs::read(root.join(css)).unwrap());
    assert_eq!(before, after);
}

#[test]
fn auto_input_exclusions_survive_file_changes_and_explicit_overrides() {
    use grimoire_css_lib::{BuildSession, Cancellation, Change, ChangeSet, SessionOptions};

    let root = tempdir().unwrap();
    let root = root.path();
    write(root, "src/page.html", "<p class=\"gap:8px\"></p>");
    grimoire(root, &["init", "--auto"]);
    let mut session = BuildSession::open(root, SessionOptions::default()).unwrap();
    let cancel = Cancellation::default();
    session.build(&cancel).unwrap();

    let changes = [
        ("src/next.html", "width:2px"),
        ("src/node_modules/lib/page.html", "color:red"),
        ("src/.private/page.html", "height:3px"),
    ];
    for (name, spell) in changes {
        write(root, name, &format!("<p class=\"{spell}\"></p>"));
    }
    session
        .apply(
            ChangeSet {
                changes: changes
                    .into_iter()
                    .map(|(name, _)| Change::PathChanged(root.join(name)))
                    .collect(),
            },
            &cancel,
        )
        .unwrap();
    let stylesheet = root.join("dist/styles.css");
    let css = fs::read_to_string(&stylesheet).unwrap();
    assert!(
        css.contains("{gap:8px;}") && css.contains("{width:2px;}"),
        "{css}"
    );
    assert!(
        !css.contains("{color:red;}") && !css.contains("{height:3px;}"),
        "{css}"
    );

    #[cfg(feature = "analyzer")]
    {
        use grimoire_css_lib::analyzer::{AnalysisSession, Analyzer};
        let summary = Analyzer::config_summary(root).unwrap();
        assert_eq!(
            summary.projects[0].input_paths,
            ["src/next.html", "src/page.html"]
        );
        let mut analysis = AnalysisSession::open(root).unwrap();
        let hidden = analysis.root().join("src/.private/draft.html");
        let visible = analysis.root().join("src/draft.html");
        analysis
            .update_document(&hidden, 1, "top:4px".into())
            .unwrap();
        analysis
            .update_document(&visible, 1, "left:5px".into())
            .unwrap();
        let snapshot = analysis.snapshot(&cancel).unwrap();
        assert_eq!(snapshot.document_version(&hidden), Some(1));
        assert!(
            Analyzer::refs_spell_snapshot(&snapshot, "top:4px")
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            Analyzer::refs_spell_snapshot(&snapshot, "left:5px")
                .unwrap()
                .len(),
            1
        );
    }

    let mut settings = config(root);
    settings["projects"][0]["inputPaths"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!("src/node_modules/lib/page.html"));
    let file = root.join("grimoire/config/grimoire.config.json");
    fs::write(&file, serde_json::to_vec(&settings).unwrap()).unwrap();
    grimoire(root, &["build"]);
    let css = fs::read_to_string(&stylesheet).unwrap();
    assert!(
        css.contains("{color:red;}") && !css.contains("{height:3px;}"),
        "{css}"
    );

    settings["projects"][0]
        .as_object_mut()
        .unwrap()
        .remove("excludeImplicitInputs");
    fs::write(&file, serde_json::to_vec(&settings).unwrap()).unwrap();
    grimoire(root, &["build"]);
    assert!(
        fs::read_to_string(stylesheet)
            .unwrap()
            .contains("{height:3px;}")
    );
}

#[test]
fn init_auto_in_an_empty_folder_writes_only_the_output_and_says_where_inputs_go() {
    let root = tempdir().unwrap();
    let out = grimoire(root.path(), &["init", "--auto"]);
    let project = &config(root.path())["projects"][0];
    assert_eq!(project["inputPaths"], serde_json::json!([]));
    assert_eq!(project["output"], "dist/styles.css");
    assert!(
        out.contains("Inputs: none (this folder has no source files). Put the paths of your source files in \"inputPaths\""),
        "{out}"
    );
}

#[cfg(unix)]
#[test]
fn auto_globs_skip_symlinks_but_a_literal_input_can_use_one() {
    use std::os::unix::fs::symlink;

    let root = tempdir().unwrap();
    let outside = tempdir().unwrap();
    let root = root.path();
    write(root, "src/page.html", "<b class=\"gap:8px\"></b>");
    write(
        root,
        "src/node_modules/page.html",
        "<b class=\"color:red\"></b>",
    );
    write(outside.path(), "page.html", "<b class=\"height:3px\"></b>");
    symlink("node_modules", root.join("src/vendor")).unwrap();
    symlink(outside.path(), root.join("src/outside")).unwrap();
    grimoire(root, &["init", "--auto"]);
    grimoire(root, &["build"]);
    let stylesheet = root.join("dist/styles.css");
    assert_eq!(
        fs::read_to_string(&stylesheet).unwrap(),
        r".gap\:8px{gap:8px;}"
    );

    let mut settings = config(root);
    settings["projects"][0]["inputPaths"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!("src/vendor/page.html"));
    fs::write(
        root.join("grimoire/config/grimoire.config.json"),
        serde_json::to_vec(&settings).unwrap(),
    )
    .unwrap();
    grimoire(root, &["build"]);
    assert!(
        fs::read_to_string(stylesheet)
            .unwrap()
            .contains("{color:red;}")
    );
}

#[test]
fn init_without_auto_writes_no_inputs_in_a_folder_with_sources() {
    let root = tempdir().unwrap();
    write(
        root.path(),
        "index.html",
        "<div class=\"display:flex\"></div>",
    );
    let out = grimoire(root.path(), &["init"]);
    assert_eq!(
        config(root.path())["projects"][0]["inputPaths"],
        serde_json::json!([])
    );
    assert!(
        out.contains("Inputs: none. Put the paths of your source files in \"inputPaths\""),
        "{out}"
    );
}

#[test]
fn build_without_a_config_uses_the_inputs_that_init_finds() {
    let root = tempdir().unwrap();
    write(
        root.path(),
        "pages/about.html",
        "<div class=\"gap:8px\"></div>",
    );
    let out = grimoire(root.path(), &["build"]);
    assert_eq!(
        config(root.path())["projects"][0]["inputPaths"],
        serde_json::json!(["pages/**/*.html"])
    );
    assert!(out.contains("Inputs: pages/**/*.html."), "{out}");
    assert!(out.contains("For HTML in the project root"), "{out}");
    let css = fs::read_to_string(root.path().join("dist/styles.css")).unwrap();
    assert!(css.contains("gap:8px"), "{css}");
}

#[test]
fn init_with_an_existing_config_keeps_its_inputs() {
    let root = tempdir().unwrap();
    grimoire(root.path(), &["init"]);
    write(
        root.path(),
        "index.html",
        "<div class=\"display:flex\"></div>",
    );
    let out = grimoire(root.path(), &["init"]);
    assert_eq!(
        config(root.path())["projects"][0]["inputPaths"],
        serde_json::json!([])
    );
    assert!(out.contains("Configuration is present"), "{out}");
}

#[test]
fn every_new_config_has_the_shared_reset_and_build_writes_it() {
    let reset = serde_json::json!([{"output": "dist/base.css", "reset": true}]);
    for args in [&["init"][..], &["init", "--auto"], &["build"]] {
        let root = tempdir().unwrap();
        write(
            root.path(),
            "index.html",
            "<link rel=\"stylesheet\" href=\"dist/base.css\"><link rel=\"stylesheet\" href=\"dist/styles.css\"><p class=\"color:red\"></p>",
        );
        grimoire(root.path(), args);
        assert_eq!(config(root.path())["shared"], reset, "{args:?}");
        if args[0] == "build" {
            let base = fs::read_to_string(root.path().join("dist/base.css")).unwrap();
            assert!(base.contains("box-sizing:border-box"), "{base}");
            assert!(
                base.contains("letter-spacing:inherit;color:inherit"),
                "{base}"
            );
        }
    }
}

#[test]
fn a_document_with_an_incorrect_form_does_not_stop_the_build() {
    // `init --auto` wrote `*.md` as an input, and the example stopped the build.
    let root = tempdir().unwrap();
    fs::write(
        root.path().join("index.html"),
        "<p class=\"color:red\"></p>\n",
    )
    .unwrap();
    fs::write(
        root.path().join("README.md"),
        "Do not write `<p class=\"[&:first-child]left:0\">`.\n",
    )
    .unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
            .current_dir(root.path())
            .args(args)
            .output()
            .unwrap()
    };
    assert!(run(&["init", "--auto"]).status.success());
    let output = run(&["build"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn the_reset_has_the_rules_of_preflight() {
    // Links should inherit the surrounding color instead of the browser default.
    let root = tempdir().unwrap();
    fs::write(
        root.path().join("index.html"),
        "<p class=\"color:red\"></p>\n",
    )
    .unwrap();
    grimoire(root.path(), &["init", "--auto"]);
    grimoire(root.path(), &["build"]);
    let base = fs::read_to_string(root.path().join("dist/base.css")).unwrap();
    for rule in [
        "*,::after,::before,::backdrop,::file-selector-button{box-sizing:border-box;margin:0;padding:0;border:0 solid}",
        "h1,h2,h3,h4,h5,h6{font-size:inherit;font-weight:inherit}",
        "a{color:inherit;-webkit-text-decoration:inherit;text-decoration:inherit}",
        "ol,ul,menu{list-style:none}",
        "img,video{max-width:100%;height:auto}",
    ] {
        assert!(base.contains(rule), "{rule}: {base}");
    }
}
