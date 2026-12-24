//! Real public API ownership contracts; expected CSS is authored independently.
use grimoire_css_lib::{
    BuildSession, Cancellation, Change, ChangeSet, GrimoireCssError, SessionOptions,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};
static SERIAL: Mutex<()> = Mutex::new(());
struct Fixture {
    root: tempfile::TempDir,
    config: Value,
    single: bool,
}
impl Fixture {
    fn new(lock: bool, single: bool) -> Self {
        let root = tempfile::tempdir_in(fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
        fs::create_dir(root.path().join("sources")).unwrap();
        fs::write(root.path().join("sources/a.txt"), "\"width:2px\"").unwrap();
        fs::write(root.path().join("z.txt"), "\"height:3px\"").unwrap();
        fs::write(root.path().join(".browserslistrc"), "defaults").unwrap();
        let mut project =
            json!({"projectName":"main","inputPaths":["sources/*.txt"],"output":"out/"});
        if single {
            project["output"] = json!("out/a.css");
        }
        let config = json!({"optimize": true,"lock":lock,"projects":[project,{"projectName":"other","inputPaths":["z.txt"],"output":"out/z.css"}]});
        let f = Self {
            root,
            config,
            single,
        };
        f.write(&f.config);
        f
    }
    fn path(&self, p: &str) -> PathBuf {
        self.root.path().join(p)
    }
    fn write(&self, c: &Value) {
        fs::write(
            self.path("grimoire/config/grimoire.config.json"),
            serde_json::to_vec(c).unwrap(),
        )
        .unwrap();
    }
    fn open(&self) -> BuildSession {
        BuildSession::open(self.root.path(), SessionOptions::default()).unwrap()
    }
    fn remove_owner(&self) {
        fs::remove_file(self.path("sources/a.txt")).unwrap();
        let mut c = self.config.clone();
        c["projects"].as_array_mut().unwrap().remove(0);
        self.write(&c);
    }
    fn change(
        &self,
        changes: Vec<Change>,
        s: &mut BuildSession,
    ) -> Result<grimoire_css_lib::BuildReport, GrimoireCssError> {
        s.apply(ChangeSet { changes }, &Cancellation::default())
    }
}
fn removed() -> Vec<Change> {
    vec![
        Change::PathRemoved("sources/a.txt".into()),
        Change::ConfigChanged(None),
    ]
}
fn assert_css(path: &Path, expected: &str) {
    assert_eq!(fs::read_to_string(path).unwrap(), expected);
}
#[test]
fn cleanup_delete_and_recreate_owned_outputs_in_both_layouts_and_lock_modes() {
    let _guard = SERIAL.lock().unwrap();
    for lock in [false, true] {
        for single in [false, true] {
            let f = Fixture::new(lock, single);
            let mut s = f.open();
            s.build(&Cancellation::default()).unwrap();
            assert_css(&f.path("out/a.css"), ".width\\:2px{width:2px}");
            f.remove_owner();
            let report = f.change(removed(), &mut s).unwrap();
            assert!(
                report
                    .removed_artifacts
                    .contains(&PathBuf::from("out/a.css"))
            );
            assert!(!f.path("out/a.css").exists());
            fs::write(f.path("sources/a.txt"), "\"width:4px\"").unwrap();
            f.write(&f.config);
            f.change(
                vec![
                    Change::PathChanged("sources/a.txt".into()),
                    Change::ConfigChanged(None),
                ],
                &mut s,
            )
            .unwrap();
            assert_css(&f.path("out/a.css"), ".width\\:4px{width:4px}");
            if !lock {
                assert!(!f.path("grimoire/grimoire.lock.json").exists());
            }
            s.close();
        }
    }
}
#[test]
fn cleanup_rename_removes_only_the_old_owned_output() {
    let _guard = SERIAL.lock().unwrap();
    for lock in [false, true] {
        for single in [false, true] {
            let f = Fixture::new(lock, single);
            let mut s = f.open();
            s.build(&Cancellation::default()).unwrap();
            fs::rename(f.path("sources/a.txt"), f.path("sources/b.txt")).unwrap();
            let mut changes = vec![
                Change::PathRemoved("sources/a.txt".into()),
                Change::PathChanged("sources/b.txt".into()),
            ];
            if f.single {
                let mut c = f.config.clone();
                c["projects"][0]["output"] = json!("out/b.css");
                f.write(&c);
                changes.push(Change::ConfigChanged(None));
            }
            let r = f.change(changes, &mut s).unwrap();
            assert!(r.removed_artifacts.contains(&PathBuf::from("out/a.css")));
            assert!(!f.path("out/a.css").exists());
            assert_css(&f.path("out/b.css"), ".width\\:2px{width:2px}");
            s.close();
        }
    }
}
#[test]
fn cleanup_rejects_foreign_edit_before_deletion_without_touching_bytes() {
    let _guard = SERIAL.lock().unwrap();
    for lock in [false, true] {
        for single in [false, true] {
            let f = Fixture::new(lock, single);
            let mut s = f.open();
            s.build(&Cancellation::default()).unwrap();
            f.remove_owner();
            fs::write(f.path("out/a.css"), "FOREIGN").unwrap();
            assert!(matches!(
                f.change(removed(), &mut s),
                Err(GrimoireCssError::ArtifactModified { .. })
            ));
            assert_css(&f.path("out/a.css"), "FOREIGN");
            s.close();
        }
    }
}
#[test]
fn cleanup_does_not_claim_equal_preexisting_css_or_old_one_shot_files() {
    let _guard = SERIAL.lock().unwrap();
    for lock in [false, true] {
        for single in [false, true] {
            let f = Fixture::new(lock, single);
            fs::create_dir(f.path("out")).unwrap();
            fs::write(f.path("out/a.css"), ".width\\:2px{width:2px}").unwrap();
            let mut s = f.open();
            s.build(&Cancellation::default()).unwrap();
            f.remove_owner();
            let r = f.change(removed(), &mut s).unwrap();
            assert!(!r.removed_artifacts.contains(&PathBuf::from("out/a.css")));
            assert_css(&f.path("out/a.css"), ".width\\:2px{width:2px}");
            s.close();
        }
    }
}
#[test]
fn cleanup_source_events_update_bundle_contributions_without_removing_project_owner() {
    let _guard = SERIAL.lock().unwrap();
    for lock in [false, true] {
        let f = Fixture::new(lock, true);
        let mut s = f.open();
        s.build(&Cancellation::default()).unwrap();
        fs::remove_file(f.path("sources/a.txt")).unwrap();
        f.change(vec![Change::PathRemoved("sources/a.txt".into())], &mut s)
            .unwrap();
        assert_css(&f.path("out/a.css"), "");
        fs::write(f.path("sources/b.txt"), "\"width:5px\"").unwrap();
        f.change(vec![Change::PathChanged("sources/b.txt".into())], &mut s)
            .unwrap();
        assert_css(&f.path("out/a.css"), ".width\\:5px{width:5px}");
        s.close();
    }
}

#[cfg(unix)]
#[test]
fn cleanup_retains_canonical_ownership_through_output_parent_alias() {
    let _guard = SERIAL.lock().unwrap();
    for lock in [false, true] {
        let mut f = Fixture::new(lock, false);
        fs::create_dir(f.path("out")).unwrap();
        std::os::unix::fs::symlink("out", f.path("alias")).unwrap();
        f.config["projects"][0]["output"] = json!("alias/");
        f.write(&f.config);
        let mut session = f.open();
        session.build(&Cancellation::default()).unwrap();
        f.remove_owner();
        let report = f.change(removed(), &mut session).unwrap();
        assert!(
            report
                .removed_artifacts
                .contains(&PathBuf::from("out/a.css"))
        );
        assert!(!f.path("out/a.css").exists());
        session.close();
    }
}

#[test]
fn one_shot_lock_false_preserves_orphaned_foreign_css() {
    let _guard = SERIAL.lock().unwrap();
    for single in [false, true] {
        let f = Fixture::new(false, single);
        let run = || {
            let output = std::process::Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
                .arg("build")
                .current_dir(f.root.path())
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        run();
        assert_css(&f.path("out/a.css"), ".width\\:2px{width:2px}");
        f.remove_owner();
        fs::write(f.path("out/a.css"), "FOREIGN OLD CSS").unwrap();
        run();
        assert_css(&f.path("out/a.css"), "FOREIGN OLD CSS");
        assert!(!f.path("grimoire/grimoire.lock.json").exists());
    }
}

#[test]
fn locked_session_revalidates_foreign_unchanged_css_and_lock_document() {
    let _guard = SERIAL.lock().unwrap();
    for single in [false, true] {
        for corrupt_lock in [false, true] {
            let f = Fixture::new(true, single);
            let mut session = f.open();
            session.build(&Cancellation::default()).unwrap();
            fs::write(f.path("sources/a.txt"), "\"width:4px\"").unwrap();
            let target = if corrupt_lock {
                "grimoire/grimoire.lock.json"
            } else {
                "out/z.css"
            };
            fs::write(f.path(target), "FOREIGN").unwrap();
            let result = f.change(
                vec![Change::PathChanged("sources/a.txt".into())],
                &mut session,
            );
            assert!(
                result.is_err(),
                "changed identity must reject accepted lock/output fast path"
            );
            if !corrupt_lock {
                assert!(matches!(
                    result,
                    Err(GrimoireCssError::ArtifactModified { .. })
                ));
            }
            assert_css(&f.path(target), "FOREIGN");
            assert_css(&f.path("out/a.css"), ".width\\:2px{width:2px}");
            session.close();
        }
    }
}
