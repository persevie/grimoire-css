# MCP Tool Surface

Grimoire CSS 2.0.0 exposes the following resources and tools over stdio.

## Resources

| MCP resource | Existing source |
|---|---|
| `grimoire://primer` | authored agent guide backed by the accepted public API and examples |
| `grimoire://components` | `component::get_all_components()` |
| `grimoire://config-schema` | bundled official configuration schema |
| `grimoire://documentation` | bundled README |

## Tools

Analysis calls use the core shared `AnalysisWorkspace` and its captured index;
the table identifies equivalent public operations, not separate per-tool scans.

| MCP tool | Existing operation | Inputs |
|---|---|---|
| `grimoire_explain` | `Analyzer::explain_class_token(root, token)` | `token` |
| `grimoire_config_summary` | `Analyzer::config_summary(root)` | none |
| `grimoire_index` | `Analyzer::index(root, top)` | optional positive `top` |
| `grimoire_lint` | `Analyzer::lint(root)` | none |
| `grimoire_dry` | `Analyzer::dry_candidates(root, min_support, min_items)` | optional positive `min_support` and `min_items` |
| `grimoire_list_variables` | `Analyzer::list_grimoire_variables(root)` | none |
| `grimoire_list_scrolls` | `Analyzer::config_summary(root).scrolls` | none |
| `grimoire_refs` | `Analyzer::refs_spell`, `refs_scroll`, or `refs_grimoire_variable` selected by explicit `kind` | `kind`, `query` |
| `grimoire_stats_spells` | `Analyzer::stats_spells(root, top)` | optional positive `top` |
| `grimoire_refs_auto` | `Analyzer::refs(root, query)`, shared with `refs` | `query` |
| `grimoire_stats` | `Analyzer::stats(root, group, token, top)`, shared with every `stats` form | optional `group`, `token`, `top` |
| `grimoire_validate_config` | `Analyzer::validate_config(root)`: official JSON Schema for main/external config + real `ConfigFs::load` | none |
| `grimoire_validate_spells` | `Analyzer::validate_spells(root, tokens)`: real explain/parser/compiler per token | `tokens` |
| `grimoire_check_project` | `Analyzer::check_project(root)`: config + indexed spells + lint + real build | none |
| `grimoire_transmute_css` | `Analyzer::transmute_and_validate(root, css, options)`: canonical transmutator + real engine validation | `content`, optional `with_oneliner` |
| `grimoire_import_css` | `Analyzer::import_css`: canonical conversion, external-scroll write, project check and file rollback | exactly one of `content`/`paths`, `import_name`, optional `replace`/`with_oneliner` |
| `grimoire_init` | the initialization command with automatic input discovery (`init --auto`) | none |
| `grimoire_build` | the shared workspace filesystem build | none |

`grimoire_explain` is the authoritative spell/scroll validation tool: success
returns the exact expanded spells and engine-generated CSS; an invalid token
returns the existing structured Grimoire CSS error. MCP does not maintain a
parallel syntax table.

## Write tools

Four tools advertise `readOnlyHint: false` and `destructiveHint: true`.

- `grimoire_init` discovers inputs and creates a missing configuration.
  It preserves an existing configuration.
- `grimoire_build` writes the configured stylesheets.
- `grimoire_check_project` validates the project and runs a build.
- `grimoire_import_css` installs one `grimoire.<name>.scrolls.json` file,
  checks the project and restores that file if verification fails.

The build stages output files before replacing them. Replacement is atomic
per file. A crash can interrupt a multi-file update.

## Root and errors

The trusted launcher fixes the project root once when constructing
the server. Tool schemas contain no root or cwd override; import `paths` are
resolved below the fixed root. Handlers pass that root
to the existing API. Existing domain errors become MCP tool errors without
parsing or altering their diagnostic text; protocol errors remain protocol
errors.
