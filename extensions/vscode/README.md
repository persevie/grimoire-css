# Grimoire CSS Toolkit

Toolkit 2.0.0 previews generated CSS, finds references and reports problems
in Grimoire CSS projects. It uses the language server to analyze unsaved
editor changes as well as files on disk.

## Quick start

1. Open a workspace containing `grimoire/config/grimoire.config.json`.
   To set up a new project, install the v2 CLI and run `grimoire_css init --auto`
   from the project root.
2. Open **GrimoireCSS** in the activity bar. Run **GrimoireCSS: Refresh**,
   then **GrimoireCSS: Check (Lint + DRY)**.
3. Place the cursor on a spell such as `{:hover}color:navy`. Run
   **GrimoireCSS: Explain Token...** to preview its CSS.

The language server must report a stable 2.x engine and parser API 2.
The extension stops incompatible servers and reports how to select a compatible
binary. For v1 projects, follow the [migration guide](https://github.com/persevie/grimoire-css/blob/main/MIGRATION.md)
before building.

## Language server

By default, the extension can download a released language server from
GitHub to VS Code global storage. It uses the download only when its SHA-256
digest matches the one that GitHub reports for the release asset. To use your
own binary, build it from the
engine repository with Rust 1.100.1.

```sh
cargo build --locked --release --features lsp --bin grimoire_css_lsp
```

Set `grimoireCss.lsp.path` to the absolute path of the executable in
`target/release`, then run **GrimoireCSS: Restart LSP**. On Windows the
filename ends in `.exe`. An explicit path takes precedence over discovery.

## Commands

Open the Command Palette and search for `GrimoireCSS:`.

| Command | Action |
| --- | --- |
| GrimoireCSS: Refresh | Refresh the Explorer, Details and Config views. |
| GrimoireCSS: Check (Lint + DRY) | Find diagnostics and groups of repeated spells. |
| GrimoireCSS: Create Scroll from DRY Candidate | Extract repeated spells into a named scroll in the project configuration. |
| GrimoireCSS: Show Details... | Inspect a definition, references and CSS previews. |
| GrimoireCSS: Explain Token... | Preview the CSS for a spell or scroll. |
| GrimoireCSS: Find Refs... | Find uses of a spell, variable or scroll. |
| GrimoireCSS: Stats... | Inspect usage counts. |
| GrimoireCSS: Open Config | Open the project configuration. |
| GrimoireCSS: Open Settings | Open Toolkit settings. |
| GrimoireCSS: Restart LSP | Restart the language server. |
| GrimoireCSS: Toggle Editor Highlights | Turn highlights on or off. |
| GrimoireCSS: Build | Compile the project in the integrated terminal. |
| GrimoireCSS: Init | Initialize the project in the integrated terminal. |

**Build** and **Init** require `grimoire_css` version 2 on the integrated
terminal’s PATH. If either fails, run `grimoire_css --version` in that terminal.
The language server executable alone cannot run CLI commands.

## Settings

- `grimoireCss.lsp.path` selects an executable by absolute path.
- `grimoireCss.lsp.prefer` accepts `auto`, `local` or `downloaded`.
- `grimoireCss.lsp.autoDownload` permits downloads from GitHub. Disable it
  when you manage the server locally.
- `grimoireCss.editorHighlights.enable`, `grimoireCss.editorHighlights.color`,
  `grimoireCss.editorHighlights.style` and `grimoireCss.editorHighlights.overviewRuler`
  control the appearance of tokens in the editor.
- `grimoireCss.trace` accepts `off`, `messages` or `verbose`.
- `grimoireCss.timeouts.executeCommandMs` limits how long the extension waits
  for a workspace command. The default is 15,000 ms.

If the sidebar stays empty, check the workspace root and configuration,
then run **GrimoireCSS: Refresh**. For persistent issues, include the engine
and extension versions in a [bug report](https://github.com/persevie/grimoire-css/issues).
