use std::collections::HashMap;

use super::{ProjectNames, ScrollDefinition, TokenPolicy};

/// Configuration for processing CSS in memory
#[derive(Debug, Clone)]
pub struct ConfigInMemory {
    /// Projects to process
    pub projects: Vec<ConfigInMemoryEntry>,
    /// Optional CSS variables for value substitution
    pub variables: Option<Vec<(String, String)>>,
    /// Optional scroll definitions
    pub scrolls: Option<HashMap<String, ScrollDefinition>>,
    /// Map of custom animation names to their CSS definitions
    pub custom_animations: HashMap<String, String>,
    /// Browserslist queries. None sets no browser targets; use Some("defaults") explicitly.
    pub browserslist_content: Option<String>,
    /// The area and clause names of the project: the config keys `areas` and `clauses`.
    pub names: ProjectNames,
    /// The token mode of the project: the config key `tokens`.
    pub tokens: TokenPolicy,
    /// The tokens that the CSS of the project declares; `CssTokens::from_styles` reads them
    /// from CSS texts.
    pub css_tokens: crate::core::css_tokens::CssTokens,
}

/// Project entry for in-memory CSS processing
#[derive(Debug, Clone)]
pub struct ConfigInMemoryEntry {
    /// Name identifier for the project
    pub name: String,
    /// Content to process for CSS classes
    pub content: Vec<String>,
}
