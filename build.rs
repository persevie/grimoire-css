//! Keep the macOS CLI linked to the FSEvents API it uses, not all of CoreServices.

use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=SDKROOT");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos")
        || env::var_os("CARGO_FEATURE_NATIVE_WATCH").is_none()
    {
        return;
    }

    let sdk = env::var_os("SDKROOT").map_or_else(
        || {
            let output = Command::new("xcrun")
                .args(["--sdk", "macosx", "--show-sdk-path"])
                .output()
                .expect("macOS native-watch requires xcrun or SDKROOT");
            assert!(
                output.status.success(),
                "xcrun could not locate the macOS SDK"
            );
            PathBuf::from(
                String::from_utf8(output.stdout)
                    .expect("macOS SDK path must be UTF-8")
                    .trim(),
            )
        },
        PathBuf::from,
    );
    let frameworks = sdk.join("System/Library/Frameworks/CoreServices.framework/Frameworks");
    assert!(
        frameworks.join("FSEvents.framework").is_dir(),
        "macOS SDK does not contain the FSEvents framework: {}",
        frameworks.display()
    );
    println!("cargo:rustc-link-search=framework={}", frameworks.display());
    // notify's binding also names the umbrella framework. Direct symbol resolution
    // plus dead stripping lets ld omit it without altering any watcher functions.
    println!("cargo:rustc-link-arg-bins=-Wl,-framework,FSEvents,-dead_strip_dylibs");
}
