use grimoire_css_lib::build;
use serde_json::{Value, json};
use std::{fs, path::Path, time::SystemTime};

fn fixture(projects: Value) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
    fs::create_dir(root.path().join("src")).unwrap();
    fs::create_dir(root.path().join("dist")).unwrap();
    fs::write(root.path().join(".browserslistrc"), "defaults").unwrap();
    fs::write(root.path().join("src/a.txt"), "\"color:red\"").unwrap();
    save(root.path(), json!({"projects":projects,"lock":false}));
    root
}
fn save(root: &Path, mut config: Value) {
    config["optimize"] = json!(true);
    fs::write(
        root.join("grimoire/config/grimoire.config.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
}
fn project(input: &str, directory: &str, output: &str) -> Value {
    json!({"projectName":output,"inputPaths":[input],"output":format!("{directory}/{output}")})
}

#[test]
fn repeated_cold_build_does_not_rewrite_equal_css_or_critical_html() {
    let root = fixture(json!([project("src/a.txt", "dist", "main.css")]));
    fs::write(
        root.path().join("src/page.html"),
        "<head></head><p class='color:blue'>",
    )
    .unwrap();
    save(
        root.path(),
        json!({"projects":[project("src/a.txt", "dist", "main.css")],"critical":[{"fileToInlinePaths":["src/page.html"],"styles":["display:grid"]}],"lock":false}),
    );
    build(root.path()).unwrap();
    let paths = [
        root.path().join("dist/main.css"),
        root.path().join("src/page.html"),
    ];
    let old = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(946684800);
    for path in &paths {
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    let bytes: Vec<_> = paths.iter().map(|path| fs::read(path).unwrap()).collect();
    build(root.path()).unwrap();
    for (path, expected) in paths.iter().zip(bytes) {
        assert_eq!(fs::read(path).unwrap(), expected);
        assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), old);
    }
}

#[cfg(unix)]
#[test]
fn missing_native_alias_owners_fail_before_earlier_project_is_published() {
    for (first, second) in [("Case.css", "case.css"), ("é.css", "e\u{301}.css")] {
        let root = fixture(json!([
            project("src/a.txt", "dist", "earlier.css"),
            project("src/a.txt", "dist", first),
            project("src/a.txt", "dist", second)
        ]));
        let probe = root.path().join("native-oracle");
        fs::create_dir(&probe).unwrap();
        fs::File::create_new(probe.join(first)).unwrap();
        let aliases = match fs::File::create_new(probe.join(second)) {
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => true,
            Ok(_) => false,
            Err(error) => panic!("{error}"),
        };
        let earlier = root.path().join("dist/earlier.css");
        fs::write(&earlier, "sentinel").unwrap();
        let result = build(root.path());
        if aliases {
            assert!(
                matches!(
                    result,
                    Err(grimoire_css_lib::GrimoireCssError::OutputConflict { .. })
                ),
                "{result:?}"
            );
            assert_eq!(fs::read_to_string(earlier).unwrap(), "sentinel");
            assert!(!root.path().join("dist").join(first).exists());
        } else {
            result.unwrap();
        }
    }
}

#[test]
fn own_stage_subtrees_do_not_enter_directory_or_critical_glob_membership() {
    let root = fixture(json!([project("src", "src", "main.css")]));
    fs::write(
        root.path().join("src/page.html"),
        "<head></head><p class='color:blue'>",
    )
    .unwrap();
    save(
        root.path(),
        json!({"projects":[project("src", "src", "main.css")],"critical":[{"fileToInlinePaths":["src/**/*.html"],"styles":["display:grid"]}],"lock":false}),
    );
    for _ in 0..2 {
        build(root.path()).unwrap();
        assert_eq!(
            fs::read_to_string(root.path().join("src/main.css")).unwrap(),
            ".color\\:blue{color:#00f}.color\\:red{color:red}"
        );
        assert_eq!(
            fs::read_to_string(root.path().join("src/page.html")).unwrap(),
            "<head><style data-grimoire-critical-css>.display\\:grid{display:grid}</style></head><p class='color:blue'>"
        );
        assert!(fs::read_dir(root.path().join("src")).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".grimoire-stage-")
        }));
    }
}

#[cfg(unix)]
#[test]
fn real_cli_file_size_write_fault_preserves_every_previous_artifact() {
    use std::process::Command;
    let root = fixture(json!([
        project("src/a.txt", "dist", "a.css"),
        project("src/b.txt", "dist", "b.css")
    ]));
    fs::write(
        root.path().join("src/b.txt"),
        (1..=300)
            .map(|n| format!("'width:{n}px'"))
            .collect::<Vec<_>>()
            .join(" "),
    )
    .unwrap();
    let binary = env!("CARGO_BIN_EXE_grimoire_css");
    let control = Command::new(binary)
        .arg("build")
        .current_dir(root.path())
        .output()
        .unwrap();
    assert!(control.status.success(), "{control:?}");
    assert!(fs::metadata(root.path().join("dist/b.css")).unwrap().len() > 1024);
    for name in ["a.css", "b.css"] {
        fs::write(root.path().join("dist").join(name), "sentinel").unwrap();
    }
    let failed = Command::new("/bin/sh")
        .arg("-c")
        .arg("trap '' XFSZ; ulimit -f 1; exec \"$1\" build")
        .arg("grimoire-write-fault")
        .arg(binary)
        // The deliberate 1 KiB process file limit also truncates LLVM profiles.
        // Keep this fault test intact without feeding a partial profile to grcov.
        .env("LLVM_PROFILE_FILE", "/dev/null")
        .current_dir(root.path())
        .output()
        .unwrap();
    assert!(!failed.status.success());
    let diagnostic = String::from_utf8_lossy(&failed.stderr).to_string()
        + &String::from_utf8_lossy(&failed.stdout);
    assert!(
        diagnostic.contains("File too large") || diagnostic.contains("os error 27"),
        "{diagnostic}"
    );
    for name in ["a.css", "b.css"] {
        assert_eq!(
            fs::read_to_string(root.path().join("dist").join(name)).unwrap(),
            "sentinel"
        );
    }
}
