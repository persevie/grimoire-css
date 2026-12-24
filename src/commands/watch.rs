//! CLI watch is a native-host facility, independent of in-memory compilation.
#[cfg(not(target_arch = "wasm32"))]
mod host;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use host::{HELP, run_cli};

#[cfg(target_arch = "wasm32")]
pub(crate) const HELP: &str = "CLI filesystem watching is unavailable in the browser.\n";

#[cfg(target_arch = "wasm32")]
pub(crate) fn run_cli(_args: &[String]) -> Result<(), crate::core::GrimoireCssError> {
    Err(crate::core::GrimoireCssError::InvalidInput(
        "CLI filesystem watching is unavailable in the browser".into(),
    ))
}
