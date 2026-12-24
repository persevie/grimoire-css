//! Resource contracts at explicit and capture boundaries.
use grimoire_css_lib::{
    GrimoireCssError, Spell, build,
    config::{ConfigFs, ScrollDefinition},
};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Seek, SeekFrom, Write},
    process::Command,
};
use tempfile::tempdir;

fn parse(raw: &str) -> Result<Option<Spell>, GrimoireCssError> {
    Spell::new(raw, &HashSet::new(), &None, (0, raw.len()), None)
}

#[test]
fn explicit_token_byte_limit_precedes_owned_spell_creation() {
    let exact = format!("--x:{}", "x".repeat(65532));
    assert!(parse(&exact).unwrap().is_some());
    let oversized = exact + "x";
    assert!(matches!(
        parse(&oversized),
        Err(GrimoireCssError::ResourceLimit {
            resource: "token bytes",
            limit: 65536,
            ..
        })
    ));
}

#[test]
fn explicit_nesting_guard_precedes_css_parsing() {
    for depth in [128, 129] {
        let raw = format!("width:{}1px{}", "calc(".repeat(depth), ")".repeat(depth));
        let result = parse(&raw);
        if depth == 128 {
            assert!(result.unwrap().is_some());
        } else {
            assert!(matches!(
                result,
                Err(GrimoireCssError::ResourceLimit {
                    resource: "CSS nesting",
                    limit: 128,
                    ..
                })
            ));
        }
    }
    for raw in [
        format!("content:'{}'", "(".repeat(129)),
        format!("width:calc(1px/*{}*/)", "(".repeat(129)),
        "background-image:url(https://example.test/icons/*)".into(),
    ] {
        assert!(parse(&raw).unwrap().is_some(), "{raw}");
    }
}

#[test]
fn mismatched_closers_cannot_reset_the_nesting_budget() {
    let raw = format!("width:{}1px{}/*x*/", "calc(]".repeat(129), ")".repeat(129));
    assert!(matches!(
        parse(&raw),
        Err(GrimoireCssError::ResourceLimit {
            resource: "CSS nesting",
            limit: 128,
            ..
        })
    ));
}

#[test]
fn scroll_expansion_depth_is_bounded_independently_of_cycle_detection() {
    for depth in [64, 65] {
        let definitions = Some(
            (0..depth)
                .map(|index| {
                    (
                        format!("s{index}"),
                        ScrollDefinition {
                            spells: vec![if index + 1 == depth {
                                "color:red".into()
                            } else {
                                format!("s{}", index + 1)
                            }],
                            spells_by_args: None,
                            declared_property: false,
                        },
                    )
                })
                .collect::<HashMap<_, _>>(),
        );
        let result = Spell::new("s0", &HashSet::new(), &definitions, (0, 2), None);
        if depth == 64 {
            assert!(result.unwrap().is_some());
        } else {
            assert!(matches!(
                result,
                Err(GrimoireCssError::ResourceLimit {
                    resource: "scroll expansion depth",
                    limit: 64,
                    ..
                })
            ));
        }
    }
}

#[test]
fn oversized_source_rejects_before_utf8_decode_and_preserves_output() {
    let root = tempdir().unwrap();
    fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
    fs::create_dir(root.path().join("dist")).unwrap();
    fs::write(root.path().join("dist/main.css"), b"preserved").unwrap();
    let path = root.path().join("input.txt");
    let mut file = fs::File::create(&path).unwrap();
    file.set_len(64 * 1024 * 1024 + 1).unwrap();
    file.seek(SeekFrom::Start(0)).unwrap();
    file.write_all(&[0xff]).unwrap();
    drop(file);
    fs::write(root.path().join("grimoire/config/grimoire.config.json"), serde_json::to_vec(&json!({
        "optimize": true, "projects":[{"projectName":"main", "inputPaths":["input.txt"], "output":"dist/main.css"}]
    })).unwrap()).unwrap();
    let error = build(root.path()).unwrap_err();
    assert!(
        matches!(
            error,
            GrimoireCssError::ResourceLimit {
                limit: 67108864,
                ..
            }
        ),
        "expected size rejection before decoding"
    );
    let source = error.source().unwrap();
    assert_eq!(source.path(), Some(path.as_path()));
    assert!(source.content().is_none());
    assert_eq!(
        fs::read(root.path().join("dist/main.css")).unwrap(),
        b"preserved"
    );
    let run = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .arg("build")
        .current_dir(root.path())
        .output()
        .unwrap();
    assert!(!run.status.success());
    let streams = [run.stdout, run.stderr].concat();
    assert!(
        streams.len() < 8192,
        "oversize diagnostic must not reload the uncaptured source"
    );
    let text = String::from_utf8_lossy(&streams);
    assert!(text.contains("grimoire_css::resource_limit") && text.contains("input.txt"));
    assert_eq!(
        fs::read(root.path().join("dist/main.css")).unwrap(),
        b"preserved"
    );
}

#[test]
fn required_external_config_read_and_json_failures_cannot_be_ignored() {
    for suffix in ["scrolls", "variables"] {
        let root = tempdir().unwrap();
        fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
        fs::write(
            root.path().join("grimoire/config/grimoire.config.json"),
            serde_json::to_vec(&json!({
                "optimize": true, "projects":[]
            }))
            .unwrap(),
        )
        .unwrap();
        let path = root
            .path()
            .join(format!("grimoire/config/grimoire.required.{suffix}.json"));
        fs::File::create(&path)
            .unwrap()
            .set_len(64 * 1024 * 1024 + 1)
            .unwrap();
        assert!(
            matches!(
                build(root.path()),
                Err(GrimoireCssError::ResourceLimit {
                    limit: 67108864,
                    ..
                })
            ),
            "{suffix}: size failure was swallowed"
        );
        fs::write(&path, b"{").unwrap();
        assert!(
            build(root.path()).is_err(),
            "{suffix}: invalid dependency returned build success"
        );
        assert!(
            matches!(ConfigFs::load(root.path()), Err(GrimoireCssError::Serde(_))),
            "{suffix}: JSON failure was swallowed"
        );
    }
}
