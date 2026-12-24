//! Project inspection commands: `explain`, `lint`, `index`, `refs`, `stats`, `list`,
//! `config`, `suggest-scrolls`. They read the project and never write files.
#[cfg(feature = "analyzer")]
use crate::analyzer::Analyzer;
use crate::core::GrimoireCssError;

use serde_json::json;
use std::path::{Path, PathBuf};

/// Top-level CLI verbs served by this module.
pub(crate) const VERBS: &[&str] = &[
    "explain",
    "lint",
    "index",
    "refs",
    "stats",
    "list",
    "config",
    "suggest-scrolls",
];

fn take_flag_value(args: &mut Vec<String>, flag: &str) -> Option<String> {
    let pos = args.iter().position(|a| a == flag)?;
    if pos + 1 >= args.len() {
        return None;
    }
    args.remove(pos);
    Some(args.remove(pos))
}

/// Runs one inspection verb. `args` is `[bin, verb, ...]`.
///
/// Output is JSON, except `explain`, which prints the generated CSS unless `--json` is given.
/// Every failure, including a missing config, is printed before the error is returned.
pub fn run_inspect_cli(mut args: Vec<String>) -> Result<(), GrimoireCssError> {
    let bin = crate::program_name(args.first()).to_string();
    args.drain(..args.len().min(1));
    let verb = if args.is_empty() {
        String::new()
    } else {
        args.remove(0)
    };

    let json_output = if let Some(pos) = args.iter().position(|a| a == "--json") {
        args.remove(pos);
        true
    } else {
        false
    };
    let cwd = std::env::current_dir()?;
    let current_dir = match take_flag_value(&mut args, "--root") {
        Some(root) => {
            let path = PathBuf::from(root);
            if path.is_absolute() {
                path
            } else {
                cwd.join(path)
            }
        }
        None => cwd,
    };

    let text_explain = verb == "explain" && !json_output;
    match run_verb(&verb, &mut args, &current_dir, text_explain) {
        Ok(()) => Ok(()),
        Err(e) => {
            // A missing config can mean a new project or a different project root.
            let hint = if current_dir
                .join("grimoire/config/grimoire.config.json")
                .is_file()
            {
                format!("For the spell syntax, run {bin} guide or read grimoire/AGENTS.md.")
            } else {
                format!(
                    "For a new project, run {bin} init --auto in its root. For an existing project, pass --root <dir> with the folder that contains grimoire/config/grimoire.config.json."
                )
            };
            if text_explain {
                println!("error: {e}\nhint: {hint}");
            } else {
                let value = json!({ "error": e.to_string(), "hint": hint });
                println!("{}", serde_json::to_string_pretty(&value).unwrap());
            }
            Err(e)
        }
    }
}

#[cfg(feature = "analyzer")]
enum Output {
    Json(serde_json::Value),
    Text(String),
}

/// Places of one candidate that `suggest-scrolls` prints.
#[cfg(feature = "analyzer")]
const SHOWN_PLACES: usize = 3;

/// Print each candidate once with its support count and a bounded list of
/// source locations. The analyzer keeps full occurrences for editor clients.
#[cfg(feature = "analyzer")]
fn compact_scroll_candidates(
    result: crate::analyzer::DryCandidatesResult,
    top: usize,
) -> serde_json::Value {
    let found = result.candidates.len();
    let candidates: Vec<serde_json::Value> = result
        .candidates
        .into_iter()
        .take(top)
        .map(|candidate| {
            let places: Vec<String> = candidate
                .occurrences
                .iter()
                .take(SHOWN_PLACES)
                .map(|place| format!("{}:{}:{}", place.file, place.line, place.column))
                .collect();
            let more_places = candidate.occurrences.len() - places.len();
            json!({
                "spells": candidate.tokens,
                "count": candidate.support,
                "places": places,
                "more_places": more_places,
            })
        })
        .collect();
    json!({
        "found": found,
        "shown": candidates.len(),
        "candidates": candidates,
        "next": "To make a scroll, add {\"name\": \"<name>\", \"spells\": [<spells>]} to the top-level \"scrolls\" in grimoire/config/grimoire.config.json. Then, in each place, replace these spells with the scroll name. --top N shows more candidates.",
    })
}

/// The first `top` values of a list — the value, the count and up to three
/// places; for a value that a token has, the tokens to use.
#[cfg(feature = "analyzer")]
fn compact_values(values: Vec<crate::analyzer::RepeatedValue>, top: usize) -> serde_json::Value {
    values
        .into_iter()
        .take(top)
        .map(|item| {
            let places: Vec<String> = item
                .occurrences
                .iter()
                .take(SHOWN_PLACES)
                .map(|place| format!("{}:{}:{}", place.file, place.line, place.column))
                .collect();
            let mut value = json!({
                "value": item.value,
                "count": item.count,
                "places": places,
                "more_places": item.occurrences.len() - places.len(),
            });
            if !item.tokens.is_empty() {
                value["use"] = item
                    .tokens
                    .iter()
                    .map(|name| format!("${name}"))
                    .collect::<Vec<_>>()
                    .into();
            }
            value
        })
        .collect::<Vec<_>>()
        .into()
}

fn usage(message: &str) -> GrimoireCssError {
    GrimoireCssError::InvalidInput(message.to_string())
}

#[cfg(not(feature = "analyzer"))]
fn run_verb(
    verb: &str,
    _args: &mut Vec<String>,
    _current_dir: &Path,
    _text_explain: bool,
) -> Result<(), GrimoireCssError> {
    Err(usage(&format!(
        "'{verb}' needs a build with the analyzer feature"
    )))
}

/// Runs the verb and prints its output.
#[cfg(feature = "analyzer")]
fn run_verb(
    verb: &str,
    args: &mut Vec<String>,
    current_dir: &Path,
    text_explain: bool,
) -> Result<(), GrimoireCssError> {
    match verb_output(verb, args, current_dir, text_explain)? {
        Output::Json(value) => println!("{}", serde_json::to_string_pretty(&value).unwrap()),
        Output::Text(text) => print!("{text}"),
    }
    Ok(())
}

#[cfg(feature = "analyzer")]
fn verb_output(
    verb: &str,
    args: &mut Vec<String>,
    current_dir: &Path,
    text_explain: bool,
) -> Result<Output, GrimoireCssError> {
    let number = |args: &mut Vec<String>, flag: &str, default: usize| {
        take_flag_value(args, flag)
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(default)
    };
    let top_flag = take_flag_value(args, "--top").and_then(|v| v.parse::<usize>().ok());
    let top = top_flag.unwrap_or(30);
    let min_support = number(args, "--min-support", 3);
    let min_items = number(args, "--min-items", 2);
    let min_uses = number(args, "--min-uses", 3);
    let token_filter = take_flag_value(args, "--token");
    ensure_root_has_config(current_dir)?;
    let value = |result: Result<_, GrimoireCssError>| {
        result.map(|res: serde_json::Value| Output::Json(res))
    };
    match verb {
        "explain" => {
            if args.is_empty() {
                return Err(usage(
                    "Usage: grimoire_css explain <spell> [<spell> ...] [--json]",
                ));
            }
            let mut results = Vec::with_capacity(args.len());
            for token in args.iter() {
                results.push(Analyzer::explain_class_token(current_dir, token)?);
            }
            if text_explain {
                Ok(Output::Text(
                    results
                        .iter()
                        .map(|r| format!("/* {} */\n{}", r.class_token, r.css))
                        .collect(),
                ))
            } else {
                Ok(Output::Json(serde_json::to_value(results).unwrap()))
            }
        }
        "lint" => value(Analyzer::lint(current_dir).map(|r| serde_json::to_value(r).unwrap())),
        "index" => {
            value(Analyzer::index(current_dir, top).map(|r| serde_json::to_value(r).unwrap()))
        }
        "suggest-scrolls" => {
            let top = top_flag.unwrap_or(10);
            let values = Analyzer::repeated_values(current_dir, min_uses)?;
            Analyzer::dry_candidates(current_dir, min_support, min_items).map(|result| {
                let mut candidates = compact_scroll_candidates(result, top);
                // Omit empty lists to preserve the existing JSON shape.
                for (key, list) in [
                    ("repeated_values", values.repeated),
                    ("use_variable", values.use_variable),
                ] {
                    if !list.is_empty() {
                        let more = list.len().saturating_sub(top);
                        candidates[key] = compact_values(list, top);
                        if more > 0 {
                            candidates[format!("more_{key}")] = more.into();
                        }
                    }
                }
                Output::Text(format!("{candidates}\n"))
            })
        }
        "config" => {
            value(Analyzer::config_summary(current_dir).map(|r| serde_json::to_value(r).unwrap()))
        }
        "refs" => match args.first() {
            Some(target) => value(Analyzer::refs(current_dir, target)),
            None => Err(usage("Usage: grimoire_css refs <query> [--json]")),
        },
        "stats" => {
            let group = args.first().map(String::as_str);
            if group.is_some_and(|g| !matches!(g, "spells" | "scrolls" | "vars")) {
                return Err(usage(
                    "Usage: grimoire_css stats [spells|scrolls|vars] [--top N] [--token <name>] [--json]",
                ));
            }
            value(Analyzer::stats(
                current_dir,
                group,
                token_filter.as_deref(),
                top,
            ))
        }
        "list" => match args.first().map(String::as_str) {
            Some("scrolls") => {
                let cfg = Analyzer::load_config(current_dir)?;
                let mut names: Vec<String> = cfg
                    .scrolls
                    .as_ref()
                    .map(|m| m.keys().cloned().collect())
                    .unwrap_or_default();
                names.sort();
                Ok(Output::Json(json!({ "scrolls": names })))
            }
            Some("vars") => value(
                Analyzer::list_grimoire_variables(current_dir).map(|vars| json!({ "vars": vars })),
            ),
            // The built-in areas with the values in effect, then the areas of the project.
            Some("areas") => {
                let cfg = Analyzer::load_config(current_dir)?;
                let built_in = crate::core::spell::BUILT_IN_AREAS
                    .iter()
                    .filter(|(name, _)| !cfg.names.areas.contains_key(*name))
                    .map(|(name, width)| {
                        json!({ "name": name, "value": format!("(min-width:{width})"), "source": "built-in" })
                    });
                let project = cfg.names.areas.iter().map(
                    |(name, value)| json!({ "name": name, "value": value, "source": "config" }),
                );
                Ok(Output::Json(
                    json!({ "areas": built_in.chain(project).collect::<Vec<_>>() }),
                ))
            }
            Some("clauses") => {
                let cfg = Analyzer::load_config(current_dir)?;
                let clauses: Vec<_> = cfg
                    .names
                    .clauses
                    .iter()
                    .map(|(name, value)| json!({ "name": name, "value": value }))
                    .collect();
                Ok(Output::Json(json!({ "clauses": clauses })))
            }
            _ => Err(usage(
                "Usage: grimoire_css list scrolls | list vars | list areas | list clauses [--json]",
            )),
        },
        _ => Err(usage(&format!("Unknown inspection command '{verb}'"))),
    }
}

/// Fails when the project root has no main config.
#[cfg(feature = "analyzer")]
pub fn ensure_root_has_config(current_dir: &Path) -> Result<(), GrimoireCssError> {
    let cfg_path = current_dir.join("grimoire/config/grimoire.config.json");
    if cfg_path.is_file() {
        Ok(())
    } else {
        Err(GrimoireCssError::InvalidInput(format!(
            "Missing config at {}",
            cfg_path.display()
        )))
    }
}

#[cfg(all(test, feature = "analyzer"))]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn args(root: &Path, rest: &[&str]) -> Vec<String> {
        let mut v = vec!["grimoire_css".to_string()];
        v.push(rest[0].to_string());
        v.extend(["--root".to_string(), root.to_string_lossy().to_string()]);
        v.extend(rest[1..].iter().map(|s| s.to_string()));
        v
    }

    #[test]
    fn missing_config_is_an_error_for_every_verb() {
        let dir = tempdir().unwrap();
        for verb in VERBS {
            let err = run_inspect_cli(args(dir.path(), &[verb, "x"])).unwrap_err();
            assert!(err.to_string().contains("Missing config"), "{verb}: {err}");
        }
    }

    #[test]
    fn present_config_is_accepted() {
        let dir = tempdir().unwrap();
        fs::create_dir_all(dir.path().join("grimoire/config")).unwrap();
        fs::write(
            dir.path().join("grimoire/config/grimoire.config.json"),
            r#"{ "projects": [{"projectName":"main","inputPaths":[], "output": "dist/styles.css"}] }"#,
        )
        .unwrap();
        ensure_root_has_config(dir.path()).unwrap();
        run_inspect_cli(args(dir.path(), &["lint", "--json"])).unwrap();
    }
}
