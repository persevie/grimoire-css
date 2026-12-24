//! CLI dispatch and project commands.

pub(crate) mod build;
mod draft;
pub mod handler;
mod init;
mod input_discovery;
pub(crate) mod inspect;
pub(crate) mod transmute;
pub(crate) mod watch;

pub use handler::*;
pub use init::InitOptions;
pub(crate) use init::init as init_project;
