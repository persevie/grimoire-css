//! `--help` points to the guide, the guide teaches the spell syntax, and the CLI prints plain output to
//! non-terminals.
use grimoire_css_lib::{AGENT_REFERENCE, CLI_HELP};
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

const RIGHT: &[&str] = &[
    "display:flex",
    "margin-top:8px",
    "color:#2563eb",
    "padding:12px_20px",
    "border:1px_solid_#e5e7eb",
    "width:calc(100%_-_8px)",
    "md__display:none",
    "(width>=900px)__gap:8px",
    "print__color:black",
    "{:hover}color:#1d4ed8",
    "{:disabled}opacity:0.5",
    "{:focus:hover}opacity:0.8",
    "grid-template-areas:'a_b'_'c_d'",
    "content:'→'",
    "{_>_p}color:red",
    "{[aria-current]}font-weight:700",
    // The rule reaches later siblings; the styled element has a plain class.
    "{:checked_~_.panel}display:block",
    // The leading underscore makes the link a descendant.
    "{_a}text-decoration:none",
    "md__{:hover}color:red",
    "color:$brand",
    "chip:#333",
    "background-color:var(--bg)",
    // Interpolate across the explicit viewport range without media queries.
    "font-size:mfs(16px_24px_320px_1600px)",
];
const WRONG: &[&str] = &[
    "display:flex_gap:8px",
    "hover:color:red",
    "md:gap:8px",
    "{a}color:red",
    "width:calc(100%-8px)",
    // A selector written as a class before spells.
    "#a:checked_+_&",
    // Two pairs of braces.
    "{{:hover}}color:red",
];
/// More examples of the guide; with RIGHT, every example of the guide.
const AGENT_RIGHT: &[&str] = &[
    "md__gap:8px",
    "(prefers-color-scheme:dark)__color:white",
    "{:hover}color:red",
    "--accent:#0ea5e9",
    "color:var(--accent)",
    // Built-in animations add their keyframes.
    "animation:fade-in_1s",
    // A custom animation from grimoire/animations/x.css; `project` writes that file.
    "animation:x_1s",
    // A pseudo-element goes in the focus.
    "{::placeholder}color:gray",
    // Areas are mobile first.
    "font-size:18px",
    "md__font-size:22px",
    // Reduced motion is a spell, not CSS in the animation file.
    "(prefers-reduced-motion:reduce)__animation:none",
    // A child with a plain class, styled by the state of its parent.
    "{:hover_.icon}color:red",
    "{[open]_.icon}opacity:1",
    // The class is not the start of the selector.
    "{.card:hover_&}opacity:1",
    "{&[data-theme=dark]}color:white",
    "{[data-theme=dark]_&}color:white",
    "{#more:checked~&}display:block",
    "{.switch:checked_+_label_+_&}display:block",
    "{:hover,:focus}color:red",
    "{:disabled:hover}opacity:0.5",
    "--my|_var:1",
    "color:var(--my|_var)",
    "font-family:'Open_Sans',_serif",
    // A clause is for one spell.
    "{::after}content:''",
    "{::after}top:0",
    "-webkit-line-clamp:2",
    "container-type:inline-size",
    "@container_(width>=480px)__gap:8px",
    "md__@supports_(display:grid)__gap:8px",
    "{_.block|_|_item}color:red",
    // The example of "How it works".
    "md__{:hover_>_a}color:red",
    "md__{:hover}color:red",
    // The examples join two properties with ';'.
    "md__{:hover}color:red;opacity:0.8",
    "{::first-letter}color:red;font-weight:700",
    // A range of widths.
    // A control that changes an element in another block.
    "{:has(#more:checked)_.panel}display:block",
    // The full guide. Each example builds with the config of `project`.
    "color:red_!important",
    "font-size:mrs(12px_24px_480px_1280px)",
    "color:g-darken(#2563eb_10)",
    "color:g-lighten(#2563eb_10)",
    "color:g-rgba(#2563eb_0.5)",
    "color:g-mix(#000000_#ffffff_50)",
    "color:g-invert(#000000)",
    "color:g-grayscale(#2563eb)",
    "box-shadow:0_3px_12px_g-rgba(#203040_0.25)",
    "padding:8px",
    "padding-top:0",
    "margin:0_0_8px",
    "tag:4px_#333",
    "md__chip:#333",
    "{:hover}chip:#333",
    "box",
    "box:8px",
    "my-prop:1",
    "color:g-darken(#2563eb_10%)",
];

fn project(classes: &str) -> tempfile::TempDir {
    let root = tempdir().unwrap();
    let config = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(
        root.path().join("index.html"),
        format!("<div class=\"{classes}\"></div>"),
    )
    .unwrap();
    // A custom animation without the optional class block, as the agent reference shows.
    let animations = root.path().join("grimoire/animations");
    fs::create_dir_all(&animations).unwrap();
    fs::write(
        animations.join("x.css"),
        "@keyframes x { from { opacity: 0; } to { opacity: 1; } }\n",
    )
    .unwrap();
    // The config mirrors the help card's config examples. Raw JSON keeps the cssVariables key order,
    // which `json!` would sort.
    fs::write(
        &config,
        r##"{
            "variables": {"brand": "#2563eb"},
            "scrolls": [{"name": "chip", "spells": ["padding:4px", "color:$"]},
                {"name": "tag", "spells": ["padding:$", "color:$"]},
                {"name": "box", "spells": [], "spellsByArgs": {"0": ["padding:4px"], "1": ["padding:$"]}}],
            "properties": ["my-prop"],
            "projects": [{"projectName": "main", "inputPaths": ["index.html"], "output": "dist/styles.css"}],
            "shared": [{"output": "dist/base.css", "reset": true, "cssVariables": {
                ":root": {"bg": "#fff"}, "[data-theme=dark]": {"bg": "#111"},
                "@media (prefers-color-scheme: dark)": {":root": {"bg": "#111"}}
            }}]
        }"##,
    )
    .unwrap();
    root
}

fn cli(dir: &Path, args: &[&str]) -> std::process::Output {
    // Captured stdout is a pipe, as for an agent or CI.
    Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

#[cfg(feature = "analyzer")]
#[test]
fn lint_reports_the_first_indexed_spell_error_and_repair() {
    let spell = "{{:hover}}color:red";
    let root = project(&format!("{spell} width:calc(100%-8px)"));
    let output = cli(root.path(), &["lint"]);
    assert!(output.status.success(), "{output:?}");
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let errors = report["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1);
    let error = &errors[0];
    assert_eq!(error["code"], "parse_error");
    let message = error["message"].as_str().unwrap();
    assert!(message.starts_with("Encountered 2 "));
    assert!(message.contains("Correct: {:hover}color:red"));
    let occurrence = &error["occurrence"];
    assert_eq!(occurrence["token"], spell);
    assert_eq!(occurrence["file"], "index.html");
    assert_eq!(occurrence["byte_offset"], "<div class=\"".len());
    assert_eq!(occurrence["byte_len"], spell.len());
    assert!(!root.path().join("dist").exists());
}

#[cfg(feature = "analyzer")]
#[test]
fn an_unnamed_media_area_has_the_same_repair_in_build_explain_and_lint() {
    let spell = "screen__@(orientation:landscape)__{:hover}content:'@(_)'";
    let fixed = "screen__(orientation:landscape)__{:hover}content:'@(_)'";
    let root = project(spell);

    for args in [&["build"][..], &["explain", spell][..]] {
        let output = cli(root.path(), args);
        assert!(!output.status.success(), "{args:?}: {output:?}");
        let diagnostic = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            diagnostic.contains("starts an at-rule without a name"),
            "{diagnostic}"
        );
        assert!(
            diagnostic.contains(&format!("Correct: {fixed}")),
            "{diagnostic}"
        );
    }

    let output = cli(root.path(), &["lint"]);
    assert!(output.status.success(), "{output:?}");
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let errors = report["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1);
    let error = &errors[0];
    assert_eq!(error["code"], "parse_error");
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains(&format!("Correct: {fixed}"))
    );
    let occurrence = &error["occurrence"];
    assert_eq!(occurrence["token"], spell);
    assert_eq!(occurrence["file"], "index.html");
    assert_eq!(occurrence["byte_offset"], "<div class=\"".len());
    assert_eq!(occurrence["byte_len"], spell.len());
    assert!(!root.path().join("dist").exists());

    fs::write(
        root.path().join("index.html"),
        format!("<div class=\"{fixed}\"></div>"),
    )
    .unwrap();
    let output = cli(root.path(), &["build"]);
    assert!(output.status.success(), "{output:?}");
    let css = fs::read_to_string(root.path().join("dist/styles.css")).unwrap();
    assert!(css.contains("@media (orientation:landscape)"), "{css}");
    assert!(css.contains("content:'@( )'"), "{css}");
}

#[test]
fn help_after_a_command_prints_the_help_and_runs_nothing() {
    // `init --help` wrote a config without inputs.
    let root = tempdir().unwrap();
    fs::write(
        root.path().join("index.html"),
        "<p class=\"color:red\"></p>",
    )
    .unwrap();
    for (args, usage) in [
        (["init", "--help"], "init [--auto] [--tokens]"),
        (["build", "--help"], "build [--optimize | --watch]"),
        (["init", "-h"], "init [--auto] [--tokens]"),
    ] {
        let output = cli(root.path(), &args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.starts_with(&format!("Usage: grimoire_css {usage}\n")));
        assert!(stdout.contains("grimoire_css guide"), "{stdout}");
        assert!(!stdout.contains("draft.css"), "{stdout}");
    }
    let output = cli(root.path(), &["build", "--watch", "--help"]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.starts_with("Usage: grimoire_css build --watch [--poll]"));
    assert!(stdout.contains("GRIMOIRE_CSS_WATCH_POLL=1"), "{stdout}");
    assert!(stdout.contains("Reconciles content every 30 s"), "{stdout}");
    assert!(!root.path().join("grimoire").exists());
    assert!(!root.path().join("AGENTS.md").exists());
    assert!(!root.path().join("dist").exists());
}

#[test]
fn poll_requires_watch_and_watch_rejects_other_build_options() {
    let root = tempdir().unwrap();
    let standalone = cli(root.path(), &["build", "--poll"]);
    assert!(!standalone.status.success(), "{standalone:?}");
    let stderr = String::from_utf8(standalone.stderr).unwrap();
    assert!(
        stderr.contains("Unknown option for build: --poll"),
        "{stderr}"
    );

    let combined = cli(root.path(), &["build", "--watch", "--poll", "--optimize"]);
    assert!(!combined.status.success(), "{combined:?}");
    let stderr = String::from_utf8(combined.stderr).unwrap();
    assert!(
        stderr.contains("watch accepts only --watch and --poll"),
        "{stderr}"
    );
    assert!(fs::read_dir(root.path()).unwrap().next().is_none());
}

#[test]
fn setup_help_distinguishes_configuring_reset_from_building_it() {
    let root = tempdir().unwrap();
    fs::write(
        root.path().join("index.html"),
        "<head><link rel=\"stylesheet\" href=\"dist/base.css\"><link rel=\"stylesheet\" href=\"dist/styles.css\"></head><p class=\"color:red\">Text</p>",
    )
    .unwrap();
    for args in [&["--help"][..], &["init", "--help"], &["guide"]] {
        let output = cli(root.path(), args);
        assert!(output.status.success(), "{output:?}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(
            stdout.contains("build writes the configured stylesheets"),
            "{stdout}"
        );
    }

    assert!(cli(root.path(), &["init", "--auto"]).status.success());
    let config: serde_json::Value = serde_json::from_slice(
        &fs::read(root.path().join("grimoire/config/grimoire.config.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(config["shared"][0]["reset"], true);
    assert_eq!(config["shared"][0]["output"], "dist/base.css");
    assert!(!root.path().join("dist").exists());

    assert!(cli(root.path(), &["build"]).status.success());
    let reset = fs::read_to_string(root.path().join("dist/base.css")).unwrap();
    let spells = fs::read_to_string(root.path().join("dist/styles.css")).unwrap();
    assert!(reset.contains("box-sizing:border-box"), "{reset}");
    assert!(spells.contains("color:red"), "{spells}");
}

#[test]
fn help_separates_draft_setup_from_manual_spell_authoring() {
    // The syntax is in the guide only, so the help and the guide cannot disagree.
    let root = tempdir().unwrap();
    for flag in ["--help", "-h", "help"] {
        let output = cli(root.path(), &[flag]);
        assert!(output.status.success());
        assert_eq!(String::from_utf8(output.stdout).unwrap(), CLI_HELP);
    }
    assert!(CLI_HELP.contains("grimoire_css draft --help"));
    assert!(!CLI_HELP.contains("draft.css"), "{CLI_HELP}");
    let command_help = cli(root.path(), &["draft", "--help"]);
    assert!(command_help.status.success());
    let command_help = String::from_utf8(command_help.stdout).unwrap();
    assert!(command_help.contains("Draft uses native ownership on Unix."));
    assert!(!command_help.contains("Manual spell authoring"));
    assert!(command_help.contains(concat!(
        r#"3. Run grimoire_css draft "$TMPDIR/draft.css"."#,
        "\n   This publishes both stylesheets.",
    )));
    assert!(
        command_help.contains("Use npm run build for rebuilds from the config and current HTML.")
    );
    for line in [
        "Start with grimoire_css guide quick for setup, core spell syntax and cascade.",
        "Add grimoire_css guide advanced for color functions, animations and rejected forms.",
        "Alternatively, grimoire_css guide spells covers both quick and advanced in one topic.",
        "The full reference is available from grimoire_css guide and grimoire/AGENTS.md.",
    ] {
        assert!(CLI_HELP.contains(line), "manual help lacks {line}");
    }
    // The topic list of --help names every topic of guide --help.
    let guide_help = cli(root.path(), &["guide", "--help"]);
    assert!(guide_help.status.success());
    let guide_help = String::from_utf8(guide_help.stdout).unwrap();
    let topics = CLI_HELP
        .lines()
        .find(|line| line.starts_with("Guide topics are "))
        .expect("topic list in --help");
    let listed: Vec<&str> = guide_help
        .lines()
        .filter_map(|line| line.strip_prefix("  "))
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    assert!(listed.len() >= 8, "{guide_help}");
    for topic in listed {
        assert!(
            topics.contains(&format!(" {topic}")),
            "--help does not list the guide topic {topic}: {topics}"
        );
    }
    for command in [
        "init [--auto]",
        "explain <spell>...    preview:",
        "suggest-scrolls",
    ] {
        assert!(CLI_HELP.contains(command), "help lacks {command}");
    }
}

#[test]
fn guide_prints_the_text_of_grimoire_agents_md_and_writes_nothing() {
    // One text for the file and the terminal.
    let root = tempdir().unwrap();
    let output = cli(root.path(), &["guide"]);
    assert!(output.status.success(), "{output:?}");
    let guide = String::from_utf8(output.stdout).unwrap();
    assert_eq!(guide, AGENT_REFERENCE);
    let (overview, manual) = guide.split_once("## Write spells by hand").unwrap();
    assert!(overview.contains("Write spells in the class attribute"));
    assert!(!overview.contains("grimoire_css init --auto"));
    assert!(manual.starts_with("\n\n1. Choose which HTML to serve."));
    assert!(
        manual.contains("If the config is missing, build detects source files and creates it.")
    );
    let (_, commands) = manual.split_once("## Commands").unwrap();
    assert!(commands.contains("grimoire_css draft --help"));
    assert!(commands.contains("Draft creates its own config."));
    // The heap-profile feature writes dhat-heap.json, so check the project files by name.
    for path in ["grimoire", "AGENTS.md", "dist"] {
        assert!(!root.path().join(path).exists(), "{path}");
    }
    assert!(cli(root.path(), &["init"]).status.success());
    assert_eq!(
        fs::read_to_string(root.path().join("grimoire/AGENTS.md")).unwrap(),
        AGENT_REFERENCE
    );
}

#[test]
fn quick_guide_keeps_core_spells_setup_and_cascade_without_writing_files() {
    let root = tempdir().unwrap();
    let quick = cli(root.path(), &["guide", "quick"]);
    assert!(quick.status.success(), "{quick:?}");
    let quick = String::from_utf8(quick.stdout).unwrap();
    let spells = cli(root.path(), &["guide", "spells"]);
    assert!(spells.status.success(), "{spells:?}");
    assert!(quick.len() < spells.stdout.len());
    for expected in [
        "area__{clause}property:value",
        "& marks the position of the spell's class selector",
        "Choose which HTML to serve.",
        "For a source index.html in the project root, use dist/base.css then dist/styles.css.",
        "To inspect or edit a new config first, run grimoire_css init --auto.",
        "It writes grimoire/config/grimoire.config.json.",
        "If the config is missing, build detects source files and creates it.",
        "The default dist/base.css sets border-box sizing",
        "It makes button backgrounds transparent.",
        "In <head>, link stylesheets relative to each served page.",
        "Put \"cssVariables\" inside a \"shared\" entry.",
        "In the default config, use the entry for dist/base.css.",
        "If you serve only dist, set links for the copies before copying.",
        "color:$brand",
        "container-type:inline-size on an ancestor",
        "@container_(width>=480px)__gap:8px",
        "CSS order is independent of class order.",
        "outline:none {:focus-visible}outline:2px_solid_currentColor",
        "Keyboard focus can match both :focus and :focus-visible.",
        "grimoire_css guide advanced",
        "grimoire_css guide config",
    ] {
        assert!(quick.contains(expected), "quick guide lacks {expected}");
    }
    assert!(!quick.contains("color:g-darken("));
    assert!(!quick.contains("animation:fade-in_1s"));
    assert!(
        String::from_utf8(cli(root.path(), &["guide", "--help"]).stdout)
            .unwrap()
            .contains("quick      core spell syntax, manual setup and cascade")
    );
    for path in ["grimoire", "AGENTS.md", "dist"] {
        assert!(!root.path().join(path).exists(), "{path}");
    }
}

#[test]
fn advanced_guide_complements_quick_and_preserves_spell_coverage() {
    let root = tempdir().unwrap();
    let topic = |name| {
        let output = cli(root.path(), &["guide", name]);
        assert!(output.status.success(), "{output:?}");
        if cfg!(feature = "heap-profile") {
            let stderr = std::str::from_utf8(&output.stderr).unwrap();
            let prefixes = [
                "dhat: Total:",
                "dhat: At t-gmax:",
                "dhat: At t-end:",
                "dhat: The data has been saved to dhat-heap.json,",
            ];
            let lines = stderr.lines().collect::<Vec<_>>();
            assert_eq!(lines.len(), prefixes.len(), "{stderr}");
            assert!(
                lines
                    .iter()
                    .zip(prefixes)
                    .all(|(line, prefix)| line.starts_with(prefix)),
                "{stderr}"
            );
        } else {
            assert!(output.stderr.is_empty(), "{output:?}");
        }
        String::from_utf8(output.stdout).unwrap()
    };
    let advanced = topic("advanced");
    let quick = topic("quick");
    let spells = topic("spells");
    for expected in [
        "color:g-darken(",
        "animation:fade-in_1s",
        "These stop the build",
        "'colr:red' (did you mean color:red?)",
        "a split value such as margin:0 0 8px",
        "inside another attribute value",
    ] {
        assert!(advanced.contains(expected), "{advanced}");
    }
    let (core, tail) = spells.split_once(&advanced).unwrap();
    assert!(!advanced.contains("## Order of the rules"));
    assert!(tail.starts_with("## Order of the rules"));
    const TOPIC_LINKS: &str = concat!(
        "For color functions, animations and rejected forms, run grimoire_css guide advanced.\n",
        "For configuration, themes and scrolls, run grimoire_css guide config.\n",
    );
    let previous_quick_size = core.trim_end().len() + 2 + tail.len() + TOPIC_LINKS.len();
    assert!(quick.len() * 10 <= previous_quick_size * 9, "{quick}");
    assert!(quick.contains(tail), "{quick}");
    assert!(quick.contains(TOPIC_LINKS), "{quick}");
    assert!(
        quick.contains(
            "For more selector examples and fluid sizing, run grimoire_css guide spells."
        )
    );
    for example in [
        "md__{:hover_>_a}color:red ->",
        "{.switch:checked_+_label_+_&}display:block",
        "font-size:mfs(16px_24px_320px_1600px)",
    ] {
        assert!(spells.contains(example), "{spells}");
        assert!(!quick.contains(example), "{quick}");
    }
    if cfg!(feature = "heap-profile") {
        assert!(root.path().join("dhat-heap.json").is_file());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    } else {
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }
}

#[test]
fn guide_topics_partition_the_full_reference_without_creating_files() {
    let root = tempdir().unwrap();
    let help = cli(root.path(), &["guide", "--help"]);
    assert!(help.status.success(), "{help:?}");
    let help = String::from_utf8(help.stdout).unwrap();
    assert!(help.contains("Usage: grimoire_css guide [topic]"), "{help}");
    assert!(
        help.lines()
            .any(|line| line.trim_start().starts_with("spells ")
                && line.contains("includes quick and advanced")),
        "{help}"
    );
    assert!(
        help.lines()
            .any(|line| line.trim_start().starts_with("config ") && line.contains("themes")),
        "{help}"
    );

    let mut combined = Vec::new();
    for (topic, heading) in [
        ("spells", "# Grimoire CSS"),
        ("build", "## Build messages"),
        ("config", "## Config:"),
        ("commands", "## Commands"),
    ] {
        assert!(help.contains(topic), "{help}");
        let output = cli(root.path(), &["guide", topic]);
        assert!(output.status.success(), "{output:?}");
        assert!(output.stdout.starts_with(heading.as_bytes()), "{output:?}");
        assert!(output.stdout.len() < AGENT_REFERENCE.len(), "{topic}");
        let text = std::str::from_utf8(&output.stdout).unwrap();
        if topic == "build" {
            assert!(output.stdout.len() * 10 <= 1_241 * 7, "{text}");
            assert!(text.contains("grimoire_css guide advanced"));
            assert!(!text.contains("margin:0 0 8px"));
            assert!(text.contains("Link checks use the configured HTML inputs."));
            assert!(
                text.contains("set hrefs for the delivered pages and copy the HTML unchanged.")
            );
            assert!(
                text.contains(
                    "If you also serve the sources, adjust links in the copies as needed."
                )
            );
            assert!(text.contains("Copy the HTML files before running grimoire_css build."));
            assert!(text.contains(
                r#"{"inputPaths": ["dist/index.html", "dist/rooms/index.html"], "output": "dist/styles.css"}"#
            ));
            assert!(text.contains("../styles.css from dist/rooms/index.html."));
        }
        combined.extend(output.stdout);
    }
    assert_eq!(combined, AGENT_REFERENCE.as_bytes());

    for args in [["guide", "unknown"], ["guide", "--json"]] {
        let output = cli(root.path(), &args);
        assert!(!output.status.success(), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(
            error.contains("quick, advanced, spells, build, config, commands"),
            "{error}"
        );
        assert!(error.contains("grimoire_css guide --help"), "{error}");
    }
    assert!(
        !cli(root.path(), &["guide", "spells", "config"])
            .status
            .success()
    );
    for path in ["grimoire", "AGENTS.md", "dist"] {
        assert!(!root.path().join(path).exists(), "{path}");
    }
}

#[test]
fn help_examples_compile_and_wrong_forms_fail() {
    let root = project(&RIGHT.join(" "));
    let output = cli(root.path(), &["build"]);
    assert!(output.status.success(), "{output:?}");
    let css = fs::read_to_string(root.path().join("dist/styles.css")).unwrap();
    for declaration in [
        "display:flex",
        "padding:12px 20px",
        "color:#2563eb",
        "opacity:0.5",
    ] {
        assert!(css.contains(declaration), "{declaration}: {css}");
    }
    let base = fs::read_to_string(root.path().join("dist/base.css")).unwrap();
    assert!(base.contains("box-sizing:border-box"), "{base}");
    // Rules follow the key order of cssVariables.
    assert!(
        base.ends_with(
            ":root {--bg: #fff;}[data-theme=dark] {--bg: #111;}\
@media (prefers-color-scheme: dark) {:root {--bg: #111;}}"
        ),
        "{base}"
    );
    for wrong in WRONG {
        let root = project(wrong);
        let output = cli(root.path(), &["build"]);
        assert!(!output.status.success(), "{wrong} was accepted");
    }
}

#[test]
fn piped_output_is_plain_with_status_summary_and_diagnostic() {
    let root = project("display:flex gap:8px");
    let output = cli(root.path(), &["build"]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.starts_with("grimoire_css build: ok ("), "{stdout}");
    assert!(
        stdout.contains("- Wrote dist/styles.css: 2 spells."),
        "{stdout}"
    );
    for noise in ["\x1b", "Ritual", "Enchanted", "Cursed", "|(", "ヽ("] {
        assert!(!stdout.contains(noise), "{noise:?} in {stdout}");
    }

    let root = project("display:flex_gap:8px");
    let output = cli(root.path(), &["build"]);
    assert!(!output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.starts_with("grimoire_css build: error\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains("An underscore joins these spells."),
        "{stdout}"
    );
    assert!(
        stdout.contains("help: Put a space between spells"),
        "{stdout}"
    );
    assert!(
        !stdout.contains('\x1b') && !stdout.contains('╭'),
        "{stdout}"
    );
}

#[test]
fn joined_spell_correction_preserves_every_spell_and_compiles() {
    let cases = [
        (
            "md__{:hover}margin:0_auto_font-family:system-ui,_sans-serif_{:focus}padding:8px_12px",
            "md__{:hover}margin:0_auto font-family:system-ui,_sans-serif {:focus}padding:8px_12px",
            ["margin:0 auto", "font-family:", "padding:8px 12px"],
        ),
        (
            "background-image:url('/hero|_wide.svg')_border:1px_solid_#123456",
            "background-image:url('/hero|_wide.svg') border:1px_solid_#123456",
            ["background-image:", "hero_wide.svg", "border:1px solid"],
        ),
        (
            "padding:6px_12px_print__font-size:14px",
            "padding:6px_12px print__font-size:14px",
            ["padding:6px 12px", "@media print", "font-size:14px"],
        ),
    ];
    for (joined, expected, declarations) in cases {
        let broken = project(joined);
        let output = cli(broken.path(), &["build"]);
        assert!(!output.status.success(), "{joined}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        let correction = stdout
            .lines()
            .find_map(|line| line.trim().strip_prefix("Correct: "));
        assert_eq!(correction, Some(expected), "{stdout}");

        let fixed = project(correction.unwrap());
        let output = cli(fixed.path(), &["build"]);
        assert!(output.status.success(), "{output:?}");
        let css = fs::read_to_string(fixed.path().join("dist/styles.css")).unwrap();
        for declaration in declarations {
            assert!(css.contains(declaration), "{declaration}: {css}");
        }
    }
}

#[test]
fn missing_mode_prints_the_help_and_fails() {
    let root = tempdir().unwrap();
    let output = cli(root.path(), &[]);
    assert!(!output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.starts_with("grimoire_css: no mode provided\n"),
        "{stdout}"
    );
    assert!(stdout.ends_with(CLI_HELP), "{stdout}");
}

#[test]
fn init_writes_the_agent_reference_once_and_build_does_not_add_it() {
    // Creating the config also creates grimoire/AGENTS.md with the agent reference.
    let root = tempdir().unwrap();
    let output = cli(root.path(), &["init"]);
    assert!(output.status.success(), "{output:?}");
    let path = root.path().join("grimoire/AGENTS.md");
    let reference = fs::read_to_string(&path).unwrap();
    assert_eq!(reference, AGENT_REFERENCE);
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("Created grimoire/AGENTS.md"), "{stdout}");
    assert!(
        stdout.contains("Run grimoire_css guide --help for topics."),
        "{stdout}"
    );

    // An existing file is kept as written; an explicit init restores a missing one.
    fs::write(&path, "custom").unwrap();
    assert!(cli(root.path(), &["init"]).status.success());
    assert_eq!(fs::read_to_string(&path).unwrap(), "custom");
    fs::remove_file(&path).unwrap();
    assert!(cli(root.path(), &["init"]).status.success());
    assert_eq!(fs::read_to_string(&path).unwrap(), AGENT_REFERENCE);

    // A build with an existing config writes no helper files into the project.
    let root = project("display:flex");
    assert!(cli(root.path(), &["build"]).status.success());
    assert!(!root.path().join("grimoire/AGENTS.md").exists());
    assert!(!root.path().join("AGENTS.md").exists());
}

// Init points the project AGENTS.md to grimoire/AGENTS.md and only ever adds.
#[test]
fn init_adds_a_pointer_to_the_project_agents_file_without_changing_its_text() {
    const POINTER: &str = "## Grimoire CSS\n\nThis project uses Grimoire CSS for styles. Start with grimoire_css guide quick.\nAdd grimoire_css guide advanced for color functions, animations and rejected forms.\nAlternatively, grimoire_css guide spells covers both quick and advanced in one topic.\nFind other topics with grimoire_css guide --help. grimoire/AGENTS.md contains the full handbook.\n";
    // No file: init creates it with the pointer only.
    let root = tempdir().unwrap();
    let output = cli(root.path(), &["init"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        fs::read_to_string(root.path().join("AGENTS.md")).unwrap(),
        POINTER
    );
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("Created AGENTS.md with a pointer")
    );
    // A second init adds nothing.
    assert!(cli(root.path(), &["init"]).status.success());
    assert_eq!(
        fs::read_to_string(root.path().join("AGENTS.md")).unwrap(),
        POINTER
    );

    // A user file: the pointer goes after the unchanged bytes, with a blank line between.
    for (user, separator) in [
        ("# Rules\n\nUse tabs.", "\n\n"),
        ("# Rules\n", "\n"),
        ("", ""),
    ] {
        let root = tempdir().unwrap();
        fs::write(root.path().join("AGENTS.md"), user).unwrap();
        let output = cli(root.path(), &["init"]);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            fs::read_to_string(root.path().join("AGENTS.md")).unwrap(),
            format!("{user}{separator}{POINTER}")
        );
    }

    // A file that already names the reference, and a file that is not UTF-8, keep their bytes or only grow.
    let root = tempdir().unwrap();
    fs::write(
        root.path().join("AGENTS.md"),
        "See grimoire/AGENTS.md for styles.\n",
    )
    .unwrap();
    assert!(cli(root.path(), &["init"]).status.success());
    assert_eq!(
        fs::read_to_string(root.path().join("AGENTS.md")).unwrap(),
        "See grimoire/AGENTS.md for styles.\n"
    );
    let root = tempdir().unwrap();
    fs::write(root.path().join("AGENTS.md"), [0xff, 0xfe, b'\n']).unwrap();
    assert!(cli(root.path(), &["init"]).status.success());
    let bytes = fs::read(root.path().join("AGENTS.md")).unwrap();
    assert_eq!(&bytes[..3], &[0xff, 0xfe, b'\n']);
    assert!(bytes.ends_with(POINTER.as_bytes()));
}

#[test]
fn inspection_hints_distinguish_missing_config_from_invalid_spells() {
    let empty = tempdir().unwrap();
    for args in [&["--help"][..], &["guide", "commands"]] {
        let output = cli(empty.path(), args);
        assert!(output.status.success(), "{output:?}");
        let help = String::from_utf8(output.stdout).unwrap();
        assert!(
            help.contains("inspection commands require an existing project config"),
            "{help}"
        );
    }
    let root = project("display:flex");
    let output = cli(root.path(), &["explain", "{has(x)}color:red", "--json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("grimoire_css guide"), "{stdout}");
    assert!(!stdout.contains("--root"), "{stdout}");

    let output = cli(empty.path(), &["config"]);
    assert!(!output.status.success(), "{output:?}");
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let hint = response["hint"].as_str().unwrap();
    assert!(hint.contains("grimoire_css init --auto"), "{response}");
    assert!(hint.contains("--root <dir>"), "{response}");
    assert!(!empty.path().join("grimoire").exists());

    let output = cli(
        empty.path(),
        &["config", "--root", root.path().to_str().unwrap()],
    );
    if cfg!(feature = "analyzer") {
        assert!(output.status.success(), "{output:?}");
    } else {
        assert!(!output.status.success(), "{output:?}");
        let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            response["error"],
            "Invalid input: 'config' needs a build with the analyzer feature"
        );
    }
    assert!(!empty.path().join("grimoire").exists());
}

#[test]
fn agent_reference_examples_compile() {
    assert!(AGENT_REFERENCE.contains("Correct:   class=\"display:flex gap:8px"));
    // The state spell goes on the element with the state.
    assert!(AGENT_REFERENCE.contains("put the spell on the element with the state"));
    // A spell can join properties with ';', so it is no longer one property.
    assert!(AGENT_REFERENCE.contains("A spell is one class token: area__{clause}property:value"));
    assert!(AGENT_REFERENCE.contains("join them with ';' and no space"));
    for line in [
        "Write all spells of an element at one time",
        "write each color that the theme changes as var(--name) from the\n   start",
        "Scrolls are optional.",
        "grimoire_css suggest-scrolls shows the sets that repeat.",
        // An invented form is not syntax.
        "A class is a spell or a plain class name. There is no other syntax",
    ] {
        assert!(AGENT_REFERENCE.contains(line), "reference lacks {line}");
    }
    assert!(AGENT_REFERENCE.contains("- area: md__gap:8px (min-width"));
    assert!(AGENT_REFERENCE.contains("- Top-level \"scrolls\": [{"));
    // The project keys in one line, the cssVariables forms, explain as a preview, and no key
    // that the config no longer has.
    assert!(AGENT_REFERENCE.contains("\"projects\": [{\"inputPaths\": [\"*.html\""));
    assert!(AGENT_REFERENCE.contains("\"output\": \"dist/styles.css\"}]"));
    assert!(AGENT_REFERENCE.contains("\"[data-theme=dark]\": {\"bg\": \"#111\"}"));
    assert!(AGENT_REFERENCE.contains("\"@media (prefers-color-scheme: dark)\""));
    assert!(AGENT_REFERENCE.contains("Preview: grimoire_css explain <spell>"));
    for text in [AGENT_REFERENCE, CLI_HELP] {
        for removed in [
            "\"version\"",
            "outputPath",
            "outputDirPath",
            "singleOutputFileName",
            "cssCustomProperties",
            "dataParam",
        ] {
            assert!(!text.contains(removed), "{removed}");
        }
        // The diagnostic should use the same vocabulary as the guide.
        assert!(!text.contains("declaration"));
    }
    for example in RIGHT.iter().chain(AGENT_RIGHT) {
        assert!(
            AGENT_REFERENCE.contains(example),
            "reference lacks {example}"
        );
    }
    let all: Vec<&str> = RIGHT.iter().chain(AGENT_RIGHT).copied().collect();
    let root = project(&all.join(" "));
    let output = cli(root.path(), &["build"]);
    assert!(output.status.success(), "{output:?}");
    let css = fs::read_to_string(root.path().join("dist/styles.css")).unwrap();
    assert!(css.contains("@keyframes x"), "{css}");
    assert!(css.contains("@keyframes fade-in"), "{css}");
    assert!(
        css.contains("font-size:clamp(16px, 0.625vw + 14px, 24px)"),
        "{css}"
    );
    assert!(css.contains("prefers-reduced-motion:reduce"), "{css}");
    assert!(css.contains(":hover .icon{color:red;}"), "{css}");
    assert!(css.contains("[open] .icon{opacity:1;}"), "{css}");
    assert!(css.contains(":checked ~ .panel{display:block;}"), "{css}");
    assert!(
        css.contains(":has(#more:checked) .panel{display:block;}"),
        "{css}"
    );
    // A state of the element with the class stands before the rest of the clause.
    assert!(css.contains(":hover > a{color:red;}"), "{css}");
    for wrong in WRONG {
        assert!(
            AGENT_REFERENCE.contains(wrong),
            "reference lacks wrong form {wrong}"
        );
    }
}

#[test]
fn the_readme_source_describes_the_current_cli_and_config() {
    // Scripts/pre_publish.sh writes README.md from this file.
    let source = include_str!("../content/about.md");
    for removed in [
        "outputDirPath",
        "singleOutputFileName",
        "cssCustomProperties",
        "grimoire_css fi",
    ] {
        assert!(!source.contains(removed), "about.md has '{removed}'");
    }
    for current in [
        "grimoire_css guide",
        "init --auto",
        "suggest-scrolls",
        "--optimize",
    ] {
        assert!(
            source.contains(current),
            "about.md does not have '{current}'"
        );
    }
}

#[test]
fn the_guide_has_no_values_of_benchmark_tasks() {
    let guide = grimoire_css_lib::AGENT_REFERENCE;
    for value in [
        "34px_56px",
        "375px_1280px",
        "#yearly",
        ".price",
        "#billing",
        "left:0",
        "translate:4px",
        "rotate:45deg",
        "#3b5bdb",
        "#1b2236",
    ] {
        assert!(!guide.contains(value), "the guide has '{value}'");
    }
}

#[cfg(not(feature = "analyzer"))]
#[test]
fn minimal_cli_reports_the_required_feature_for_inspection_commands() {
    let root = project("display:flex");
    for args in [
        &["explain", "display:flex", "--json"][..],
        &["lint"],
        &["config"],
        &["list", "vars"],
        &["suggest-scrolls"],
        &["index"],
        &["stats"],
        &["refs", "display:flex"],
    ] {
        let output = cli(root.path(), args);
        assert!(!output.status.success(), "{args:?}: {output:?}");
        let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            response["error"],
            format!(
                "Invalid input: '{}' needs a build with the analyzer feature",
                args[0]
            ),
            "{args:?}: {response}"
        );
        assert!(
            response["hint"]
                .as_str()
                .unwrap()
                .contains("grimoire_css guide")
        );
    }
    assert!(!root.path().join("dist/styles.css").exists());
}
