//! Filesystem and in-memory builds share spell expansion and CSS generation.

mod css_builder_base;
pub(crate) use css_builder_base::media_query_min_width;
pub(crate) mod css_builder_fs;
pub(crate) mod css_builder_in_memory;
mod generation_cache;

pub use css_builder_base::*;
pub use css_builder_fs::*;
pub use css_builder_in_memory::*;
