//! The native watcher must not add the CoreServices umbrella to ordinary CLI startup.

#![cfg(all(target_os = "macos", feature = "native-watch"))]

use std::process::Command;

#[test]
fn native_cli_links_fsevents_without_the_coreservices_umbrella() {
    let result = Command::new("otool")
        .args(["-L", env!("CARGO_BIN_EXE_grimoire_css")])
        .output()
        .expect("otool must be available with the macOS build tools");
    assert!(result.status.success(), "otool failed: {result:?}");
    let output = String::from_utf8(result.stdout).expect("otool output must be UTF-8");
    let libraries: Vec<_> = output
        .lines()
        .skip(1)
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    assert!(
        libraries.iter().any(|path| path.ends_with(
            "/CoreServices.framework/Versions/A/Frameworks/FSEvents.framework/Versions/A/FSEvents"
        )),
        "native CLI must retain FSEvents: {output}"
    );
    assert!(
        !libraries
            .contains(&"/System/Library/Frameworks/CoreServices.framework/Versions/A/CoreServices"),
        "ordinary CLI startup must not load the CoreServices umbrella: {output}"
    );
}
