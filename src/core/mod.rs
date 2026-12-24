//! Project configuration, spell parsing, CSS generation and output ownership.

mod animations;
mod artifact_manifest;
pub mod build_summary;
pub(crate) mod build_workers;
pub(crate) mod cancellation;
mod capture_budget;
mod css_comments;
mod css_generator;
pub(crate) mod css_parser_stack;
pub(crate) mod directory_listing;
pub(crate) mod draft;
mod file_tracker;
mod filesystem;
pub(crate) mod input_limits;
pub(crate) mod input_paths;
pub(crate) mod metadata_budget;
mod output_budget;
mod output_plan;
mod prepared_artifact;
mod publisher;
#[cfg(test)]
pub(crate) mod race_points;
pub use publisher::PublicationRecovery;

pub(crate) mod build_session;
pub mod compiled_css;
pub mod component;
pub mod config;
pub mod css_builder;
pub mod css_optimizer;
pub mod css_tokens;
pub mod grimoire_css_error;
pub(crate) mod invalid_value;
pub mod parser;
mod selector_composition;
pub(crate) mod session_budget;
mod settings_identity;
mod source_capture;
pub mod source_file;
pub(crate) mod source_store;
pub mod spell;
mod spell_syntax;
pub(crate) mod template_advice;
pub(crate) mod token_policy;
pub(crate) mod unitless_length;
pub(crate) mod variable_reference;

pub(crate) use capture_budget::PROCESS_CAPTURE_BUDGET;
pub use compiled_css::*;
pub use config::*;
pub use css_builder::*;
pub(crate) use css_generator::CssGenerator;
pub use css_optimizer::*;
#[cfg(unix)]
pub(crate) use filesystem::UnixInputRoot;
pub use filesystem::*;
pub use grimoire_css_error::*;
pub use source_file::*;
// Keep the color toolkit available through the engine’s public API.
pub use grimoire_css_color_toolkit_lib::*;

#[cfg(feature = "lsp")]
pub fn list_builtin_animation_names() -> Vec<String> {
    let mut names: Vec<String> = animations::ANIMATIONS.keys().cloned().collect();
    names.sort();
    names
}

#[cfg(feature = "lsp")]
pub fn get_builtin_animation_css(name: &str) -> Option<String> {
    animations::ANIMATIONS.get(name).cloned()
}

#[cfg(feature = "lsp")]
pub fn list_spell_color_functions() -> Vec<(&'static str, &'static str)> {
    css_generator::color_functions::list_spell_color_functions()
}
