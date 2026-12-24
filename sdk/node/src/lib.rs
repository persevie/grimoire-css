#![deny(clippy::all)]

#[macro_use]
extern crate napi_derive;

#[cfg(feature = "sdk-controls")]
mod controls;
#[cfg(feature = "sdk-controls")]
pub use controls::{
  control_admitted, control_arm, control_decimal, control_reached, control_release, control_runs,
  control_tag,
};
mod owner;
#[cfg(feature = "sdk-controls")]
pub use owner::control_sync_compile;
pub use owner::{NativeStats, native_stats};
mod protocol;
mod scheduler;

mod project;
pub use project::{BuildSummary, ProjectWithoutSpells, SpellWarning, build, init, run_cli};

#[napi(object)]
pub struct EngineInfo {
  pub sdk_contract: u32,
  pub sdk_version: String,
  pub engine_version: String,
  pub engine_source_hash: String,
  pub binding_build_id: String,
  pub target: String,
}

#[napi]
pub fn engine_info() -> EngineInfo {
  EngineInfo {
    sdk_contract: 1,
    sdk_version: env!("GCSS_SDK_VERSION").into(),
    engine_version: env!("GCSS_ENGINE_VERSION").into(),
    engine_source_hash: env!("GCSS_ENGINE_SOURCE_HASH").into(),
    binding_build_id: env!("GCSS_BINDING_BUILD_ID").into(),
    target: env!("GCSS_TARGET").into(),
  }
}
