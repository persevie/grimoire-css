//! Filesystem project API: `build` and `init` run off the Node event
//! loop and resolve with a result or reject with the engine error; `runCli` serves the
//! npm CLI wrapper.
use napi::{Env, Status, Task, bindgen_prelude::AsyncTask};
use napi_derive::napi;
use std::path::PathBuf;

#[napi(object)]
pub struct SpellWarning {
  pub path: String,
  /// 1-based; 0 when the file changed after capture and the position is unknown.
  pub line: u32,
  pub column: u32,
  pub token: String,
  pub message: String,
}

#[napi(object)]
pub struct ProjectWithoutSpells {
  pub name: String,
  pub input_files: u32,
}

#[napi(object)]
pub struct BuildSummary {
  /// Project output files (shared and critical outputs excluded).
  pub outputs: Vec<String>,
  pub spell_uses: u32,
  pub projects_without_spells: Vec<ProjectWithoutSpells>,
  /// Classes that build but may not do what you want (`colr:red`, `{:hoverr}color:red`).
  pub spell_warnings: Vec<SpellWarning>,
}

#[derive(Clone, Copy)]
enum Operation {
  Build,
  Init,
}

pub struct ProjectTask {
  root: Option<String>,
  operation: Operation,
}

fn count(value: usize) -> u32 {
  u32::try_from(value).unwrap_or(u32::MAX)
}

impl Task for ProjectTask {
  type Output = Option<grimoire_css_lib::BuildSummary>;
  type JsValue = Option<BuildSummary>;

  fn compute(&mut self) -> napi::Result<Self::Output> {
    let root = match &self.root {
      Some(root) => PathBuf::from(root),
      None => std::env::current_dir()?,
    };
    let result = match self.operation {
      Operation::Build => grimoire_css_lib::build(&root).map(Some),
      Operation::Init => grimoire_css_lib::init(&root).map(|()| None),
    };
    // The CLI text: code, message, source excerpt and help.
    result.map_err(|error| napi::Error::new(Status::GenericFailure, error.report()))
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> napi::Result<Self::JsValue> {
    Ok(output.map(|summary| {
      BuildSummary {
        outputs: summary
          .outputs
          .iter()
          .map(|path| path.display().to_string())
          .collect(),
        spell_uses: count(summary.spell_uses),
        projects_without_spells: summary
          .projects_without_spells
          .into_iter()
          .map(|(name, files)| ProjectWithoutSpells {
            name,
            input_files: count(files),
          })
          .collect(),
        spell_warnings: summary
          .spell_warnings
          .into_iter()
          .map(|warning| SpellWarning {
            path: warning.path.display().to_string(),
            line: count(warning.line),
            column: count(warning.column),
            token: warning.token,
            message: warning.message,
          })
          .collect(),
      }
    }))
  }
}

/// Builds the project at `root` (default: current directory).
#[napi(ts_return_type = "Promise<BuildSummary>")]
pub fn build(root: Option<String>) -> AsyncTask<ProjectTask> {
  AsyncTask::new(ProjectTask {
    root,
    operation: Operation::Build,
  })
}

/// Creates the config and `grimoire/AGENTS.md` at `root` if they are missing.
#[napi(ts_return_type = "Promise<void>")]
pub fn init(root: Option<String>) -> AsyncTask<ProjectTask> {
  AsyncTask::new(ProjectTask {
    root,
    operation: Operation::Init,
  })
}

/// Runs the Grimoire CSS command line with `args` (without the program name) and
/// returns the process exit code. Only for the npm CLI wrapper.
#[napi]
pub fn run_cli(args: Vec<String>) -> i32 {
  let mut argv = vec!["grimoire_css".to_string()];
  argv.extend(args);
  match grimoire_css_lib::run_cli(argv) {
    Ok(()) => 0,
    Err(_) => 1,
  }
}
