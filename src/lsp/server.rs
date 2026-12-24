//! Feature-gated LSP server implementation.
//!
//! This module is used by the `grimoire_css_lsp` binary.

use crate::{
    SourceText, Spell,
    analyzer::{AnalysisSnapshot, AnalysisWorkspace, Analyzer},
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::RwLock;
use tower_lsp::{
    Client, LanguageServer, LspService, Server,
    jsonrpc::{Error as JsonRpcError, Result as JsonRpcResult},
    lsp_types::request::RegisterCapability,
    lsp_types::*,
};

fn lsp_execute_commands() -> Vec<String> {
    vec![
        // Canonical (mirrors `fi`)
        "grimoirecss.listScrolls".to_string(),
        "grimoirecss.listVars".to_string(),
        // UI-focused (for IDE clients)
        "grimoirecss.explorerIndex".to_string(),
        "grimoirecss.entityDetails".to_string(),
        // Editor UI helpers
        "grimoirecss.documentSpells".to_string(),
        "grimoirecss.tokenAt".to_string(),
        "grimoirecss.index".to_string(),
        "grimoirecss.lint".to_string(),
        "grimoirecss.configSummary".to_string(),
        "grimoirecss.dryCandidates".to_string(),
        "grimoirecss.dryCreateScroll".to_string(),
        "grimoirecss.refs".to_string(),
        "grimoirecss.explain".to_string(),
        "grimoirecss.stats".to_string(),
    ]
}

#[derive(Debug, Default)]
struct State {
    root_dir: Option<PathBuf>,
    workspace: Option<Arc<AnalysisWorkspace>>,
}

struct CancelOnDrop {
    cancel: crate::Cancellation,
    armed: bool,
}
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if self.armed {
            self.cancel.cancel()
        }
    }
}

#[derive(Debug)]
struct Backend {
    client: Client,
    state: Arc<RwLock<State>>,
}

#[derive(Debug, Clone)]
enum EntityAtCursor {
    Scroll(String),
    GrimoireVariable(String),
}

struct CursorToken {
    token: String,
    span: (usize, usize),
    range: Range,
    cursor: usize,
    config: Option<Arc<crate::config::ConfigFs>>,
}
impl CursorToken {
    fn variable(&self) -> Option<String> {
        extract_dollar_identifier_at(&self.token, self.cursor)
    }
}

impl Backend {
    async fn root_dir(&self) -> Option<PathBuf> {
        self.state.read().await.root_dir.clone()
    }

    async fn workspace(&self) -> JsonRpcResult<Arc<AnalysisWorkspace>> {
        self.state
            .read()
            .await
            .workspace
            .clone()
            .ok_or_else(|| JsonRpcError::invalid_params("Missing workspace root"))
    }
    async fn set_root_dir(&self, root: PathBuf) -> JsonRpcResult<()> {
        let path = root.clone();
        let workspace = tokio::task::spawn_blocking(move || AnalysisWorkspace::open(&path))
            .await
            .map_err(to_jsonrpc)?
            .map_err(to_analysis_error)?;
        let mut state = self.state.write().await;
        state.root_dir = Some(root);
        state.workspace = Some(workspace);
        Ok(())
    }
    async fn query<T: Send + 'static>(
        &self,
        work: impl FnOnce(&AnalysisSnapshot, &crate::Cancellation) -> Result<T, crate::GrimoireCssError>
        + Send
        + 'static,
    ) -> JsonRpcResult<T> {
        let workspace = self.workspace().await?;
        let task = workspace.task().map_err(to_analysis_error)?;
        let mut guard = CancelOnDrop {
            cancel: task.cancellation(),
            armed: true,
        };
        let result = tokio::task::spawn_blocking(move || task.query(work))
            .await
            .map_err(to_jsonrpc)?;
        guard.armed = false;
        result.map_err(to_analysis_error)
    }
    async fn model<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Path, &crate::Cancellation) -> Result<T, crate::GrimoireCssError>
        + Send
        + 'static,
    ) -> JsonRpcResult<T> {
        let workspace = self.workspace().await?;
        let task = workspace.task().map_err(to_analysis_error)?;
        let mut guard = CancelOnDrop {
            cancel: task.cancellation(),
            armed: true,
        };
        let result = tokio::task::spawn_blocking(move || task.model(work))
            .await
            .map_err(to_jsonrpc)?;
        guard.armed = false;
        result.map_err(to_analysis_error)
    }
    async fn update_open_document(
        &self,
        file_path: PathBuf,
        version: i64,
        content: String,
        open: bool,
    ) {
        let result = self.workspace().await.and_then(|workspace| {
            if open {
                workspace
                    .open_document(&file_path, version, content)
                    .map(|_| true)
                    .map_err(to_analysis_error)
            } else {
                workspace
                    .change_document(&file_path, version, content)
                    .map_err(to_analysis_error)
            }
        });
        if let Err(error) = result {
            self.client
                .log_message(MessageType::ERROR, error.message.to_string())
                .await;
        }
    }
    async fn remove_open_document(&self, file_path: &Path) {
        if let Ok(workspace) = self.workspace().await
            && let Err(error) = workspace.close_document(file_path)
        {
            self.client
                .log_message(MessageType::ERROR, error.to_string())
                .await;
        }
    }
    async fn read_document(
        &self,
        file_path: &Path,
        optional: bool,
    ) -> JsonRpcResult<Option<Arc<SourceText>>> {
        let workspace = self.workspace().await?;
        let task = workspace.task().map_err(to_analysis_error)?;
        let path = file_path.to_owned();
        let mut guard = CancelOnDrop {
            cancel: task.cancellation(),
            armed: true,
        };
        let result = tokio::task::spawn_blocking(move || task.document(&path))
            .await
            .map_err(to_jsonrpc)?;
        guard.armed = false;
        match result {
            Err(crate::GrimoireCssError::Io(error))
                if optional && error.kind() == std::io::ErrorKind::NotFound =>
            {
                Ok(None)
            }
            Err(error) => Err(to_analysis_error(error)),
            Ok(source) => source
                .content()
                .cloned()
                .map(Some)
                .ok_or_else(JsonRpcError::internal_error),
        }
    }
    async fn read_document_text(&self, path: &Path) -> JsonRpcResult<Arc<SourceText>> {
        self.read_document(path, false)
            .await?
            .ok_or_else(JsonRpcError::internal_error)
    }
    async fn cached_lint(&self, _root: &Path) -> JsonRpcResult<crate::analyzer::LintResult> {
        self.query(|snapshot, _| Analyzer::lint_snapshot(snapshot))
            .await
    }
    async fn cached_refs_scroll(
        &self,
        _root: &Path,
        name: &str,
    ) -> JsonRpcResult<Vec<crate::analyzer::ScrollReference>> {
        let name = name.to_owned();
        self.query(move |snapshot, _| Analyzer::refs_scroll_snapshot(snapshot, &name))
            .await
    }
    async fn cached_refs_grimoire_variable(
        &self,
        _root: &Path,
        name: &str,
    ) -> JsonRpcResult<Vec<crate::analyzer::GrimoireVariableReference>> {
        let name = name.to_owned();
        self.query(move |snapshot, _| Analyzer::refs_grimoire_variable_snapshot(snapshot, &name))
            .await
    }
    async fn cached_list_grimoire_variables(
        &self,
        _root: &Path,
    ) -> JsonRpcResult<Vec<crate::analyzer::GrimoireVariableDefinition>> {
        self.model(|root, _| Analyzer::list_grimoire_variables(root))
            .await
    }
    async fn project_matching_locations(
        &self,
        needles: Vec<String>,
    ) -> JsonRpcResult<Vec<Location>> {
        let display_root = self
            .root_dir()
            .await
            .ok_or_else(|| JsonRpcError::invalid_params("Missing workspace root"))?;
        let canonical_root = self.workspace().await?.root().to_owned();
        self.query(move |snapshot, cancel| {
            let cfg = snapshot.config();
            let mut locations = Vec::new();
            for (path, view) in snapshot.project_sources() {
                cancel.control().check()?;
                let view = view
                    .map_err(|message| crate::GrimoireCssError::InvalidInput(message.to_owned()))?;
                for item in view.occurrences() {
                    let Some(spell) = Spell::new_with_names(
                        item.token,
                        &cfg.shared_spells,
                        &cfg.scrolls,
                        &cfg.names,
                        item.byte_span,
                        None,
                    )?
                    else {
                        continue;
                    };
                    let matched = if let Some(expanded) = &spell.scroll_spells {
                        expanded.iter().any(|spell| {
                            needles
                                .iter()
                                .any(|needle| spell.raw_spell.contains(needle))
                        })
                    } else {
                        needles
                            .iter()
                            .any(|needle| spell.raw_spell.contains(needle))
                    };
                    let display_path = path
                        .strip_prefix(&canonical_root)
                        .map_or_else(|_| path.to_owned(), |relative| display_root.join(relative));
                    if matched && let Some(uri) = Self::path_to_uri(&display_path) {
                        locations.push(Location {
                            uri,
                            range: indexed_range(item.range),
                        });
                    }
                }
            }
            Ok(locations)
        })
        .await
    }
    async fn locations(
        &self,
        occurrences: Vec<crate::analyzer::TokenOccurrence>,
    ) -> JsonRpcResult<Vec<Option<Location>>> {
        let root = self
            .root_dir()
            .await
            .ok_or_else(|| JsonRpcError::invalid_params("Missing workspace root"))?;
        let requested = occurrences.clone();
        let workspace = self.workspace().await?;
        let indexed = self
            .query(move |snapshot, _| {
                let mut wanted = std::collections::BTreeMap::<
                    PathBuf,
                    std::collections::BTreeSet<(usize, usize)>,
                >::new();
                for occ in &requested {
                    let path = workspace.document_path(&root.join(&occ.file))?;
                    wanted
                        .entry(path)
                        .or_default()
                        .insert((occ.byte_offset, occ.byte_len));
                }
                let mut found = HashMap::new();
                for (path, spans) in wanted {
                    if let Some(view) = snapshot.document(&path)? {
                        for item in view.occurrences() {
                            if spans.contains(&item.byte_span) {
                                found.insert(
                                    (path.clone(), item.byte_span),
                                    indexed_range(item.range),
                                );
                            }
                        }
                    }
                }
                Ok(found)
            })
            .await?;
        let workspace = self.workspace().await?;
        let root = self.root_dir().await.unwrap();
        let mut texts = HashMap::new();
        let mut result = Vec::with_capacity(occurrences.len());
        for occ in occurrences {
            let path = workspace
                .document_path(&root.join(&occ.file))
                .map_err(to_analysis_error)?;
            let location = if let Some(range) =
                indexed.get(&(path.clone(), (occ.byte_offset, occ.byte_len)))
            {
                Self::path_to_uri(&root.join(&occ.file)).map(|uri| Location { uri, range: *range })
            } else {
                if !texts.contains_key(&path) {
                    texts.insert(path.clone(), self.read_document_text(&path).await?);
                }
                location_in_text(&root, &occ, &texts[&path])
            };
            result.push(location);
        }
        Ok(result)
    }
    async fn load_config(&self) -> JsonRpcResult<crate::config::ConfigFs> {
        self.model(|root, _| Analyzer::load_config(root)).await
    }

    fn uri_to_path(uri: &Url) -> Option<PathBuf> {
        uri.to_file_path().ok()
    }

    fn path_to_uri(path: &Path) -> Option<Url> {
        Url::from_file_path(path).ok()
    }

    async fn token_at_position(
        &self,
        file_path: &Path,
        position: Position,
    ) -> JsonRpcResult<Option<CursorToken>> {
        if file_path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value.eq_ignore_ascii_case("json"))
        {
            let content = self.read_document_text(file_path).await?;
            // JSON position/escape walking can cover a large admitted document.
            // Keep it inside the existing bounded worker, like source queries.
            return self
                .model(move |_, _| {
                    let result = (|| -> JsonRpcResult<Option<CursorToken>> {
                        let offset =
                            position_to_offset_utf16(&content, position).ok_or_else(|| {
                                JsonRpcError::invalid_params("Position is outside this document")
                            })?;
                        if let Some((token, start, len)) =
                            extract_json_string_literal_at_byte_offset(&content, offset)
                        {
                            let cursor =
                                json_decoded_cursor(&content[start..start + len], offset - start)
                                    .ok_or_else(JsonRpcError::internal_error)?;
                            let range = text_range(&content, start, len)
                                .ok_or_else(JsonRpcError::internal_error)?;
                            return Ok(Some(CursorToken {
                                token,
                                span: (start, len),
                                range,
                                cursor,
                                config: None,
                            }));
                        }
                        Ok(None)
                    })();
                    Ok(result)
                })
                .await?;
        }
        let workspace = self.workspace().await?;
        let path = workspace
            .document_path(file_path)
            .map_err(to_analysis_error)?;
        self.query(move |snapshot, _| {
            let Some(item) = snapshot
                .document(&path)?
                .and_then(|view| view.token_at_utf16(position.line, position.character))
            else {
                return Ok(None);
            };
            let line = position.line - item.range.start.line;
            let column = if line == 0 {
                position.character - item.range.start.utf16_column
            } else {
                position.character
            };
            let cursor = position_to_offset_utf16(item.token, Position::new(line, column))
                .ok_or_else(|| {
                    crate::GrimoireCssError::InvalidInput(
                        "Cursor is not a UTF16 token boundary".into(),
                    )
                })?;
            Ok(Some(CursorToken {
                token: item.token.to_owned(),
                span: item.byte_span,
                range: indexed_range(item.range),
                cursor,
                config: Some(snapshot.config_handle()),
            }))
        })
        .await
    }
    async fn cursor_config(
        &self,
        token: &CursorToken,
    ) -> JsonRpcResult<Arc<crate::config::ConfigFs>> {
        if let Some(config) = &token.config {
            Ok(config.clone())
        } else {
            self.load_config().await.map(Arc::new)
        }
    }

    async fn resolve_entity_at(
        &self,
        file_path: &Path,
        position: Position,
    ) -> JsonRpcResult<Option<EntityAtCursor>> {
        let Some(found) = self.token_at_position(file_path, position).await? else {
            return Ok(None);
        };
        let token = &found.token;
        let (start, len) = found.span;
        // Prefer the most specific thing under the cursor: `$var`, then scroll name.
        if let Some(var) = found.variable() {
            return Ok(Some(EntityAtCursor::GrimoireVariable(var)));
        }

        let cfg = self.cursor_config(&found).await?;
        let spell = Spell::new_with_names(
            token,
            &cfg.shared_spells,
            &cfg.scrolls,
            &cfg.names,
            (start, len),
            None,
        )
        .map_err(to_jsonrpc)?;

        let Some(spell) = spell else {
            return Ok(None);
        };

        if spell.scroll_spells.is_some()
            && !spell.is_declaration_group()
            && !spell.component().is_empty()
        {
            Ok(Some(EntityAtCursor::Scroll(spell.component().to_string())))
        } else {
            Ok(None)
        }
    }

    async fn find_scroll_definition(&self, scroll_name: &str) -> JsonRpcResult<Option<Location>> {
        Ok(self
            .find_scroll_definitions(scroll_name)
            .await?
            .into_iter()
            .next())
    }

    async fn find_scroll_definitions(&self, scroll_name: &str) -> JsonRpcResult<Vec<Location>> {
        let root = self
            .root_dir()
            .await
            .ok_or_else(|| JsonRpcError::invalid_params("Missing workspace root"))?;

        let config_dir = root.join("grimoire").join("config");
        let main_config = config_dir.join("grimoire.config.json");

        // Search in main config first, then in external scroll files.
        let mut files = vec![main_config];
        if let Ok(entries) = glob::glob(
            config_dir
                .join("grimoire.*.scrolls.json")
                .to_string_lossy()
                .as_ref(),
        ) {
            for p in entries.flatten() {
                files.push(p);
            }
        }

        let mut out = Vec::new();

        for file in files {
            let Some(content) = self.read_document(&file, true).await? else {
                continue;
            };

            // Precise search: only within the `scrolls: [...]` array.
            let Some((start, end)) = find_scroll_name_value_in_scrolls_array(&content, scroll_name)
            else {
                continue;
            };

            let start_pos = offset_to_position_utf16(&content, start);
            let end_pos = offset_to_position_utf16(&content, end);
            if let (Some(start_pos), Some(end_pos)) = (start_pos, end_pos)
                && let Some(uri) = Self::path_to_uri(&file)
            {
                out.push(Location {
                    uri,
                    range: Range {
                        start: start_pos,
                        end: end_pos,
                    },
                });
            }
        }

        Ok(out)
    }

    async fn find_grimoire_variable_definition(
        &self,
        var_name: &str,
    ) -> JsonRpcResult<Option<Location>> {
        Ok(self
            .find_grimoire_variable_definitions(var_name)
            .await?
            .into_iter()
            .next())
    }

    async fn find_grimoire_variable_definitions(
        &self,
        var_name: &str,
    ) -> JsonRpcResult<Vec<Location>> {
        let root = self
            .root_dir()
            .await
            .ok_or_else(|| JsonRpcError::invalid_params("Missing workspace root"))?;

        let config_dir = root.join("grimoire").join("config");
        let main_config = config_dir.join("grimoire.config.json");

        // main config first, then external variable files.
        let mut files = Vec::new();
        if main_config.is_file() {
            files.push(main_config);
        }

        if let Ok(entries) = glob::glob(
            config_dir
                .join("grimoire.*.variables.json")
                .to_string_lossy()
                .as_ref(),
        ) {
            for p in entries.flatten() {
                if p.is_file() {
                    files.push(p);
                }
            }
        }

        let mut out = Vec::new();

        for file in files {
            let Some(content) = self.read_document(&file, true).await? else {
                continue;
            };

            let Some((start, end)) =
                find_object_member_key_in_named_object(&content, "variables", var_name)
            else {
                continue;
            };

            let Some(start_pos) = offset_to_position_utf16(&content, start) else {
                continue;
            };
            let Some(end_pos) = offset_to_position_utf16(&content, end) else {
                continue;
            };
            let Some(uri) = Self::path_to_uri(&file) else {
                continue;
            };

            out.push(Location {
                uri,
                range: Range {
                    start: start_pos,
                    end: end_pos,
                },
            });
        }

        Ok(out)
    }
}

#[tower_lsp::async_trait]
impl LanguageServer for Backend {
    async fn initialize(&self, params: InitializeParams) -> JsonRpcResult<InitializeResult> {
        let root = params
            .root_uri
            .and_then(|u| u.to_file_path().ok())
            .or_else(|| {
                params
                    .workspace_folders
                    .as_ref()
                    .and_then(|wf| wf.first())
                    .and_then(|wf| wf.uri.to_file_path().ok())
            })
            .or_else(|| std::env::current_dir().ok());

        if let Some(root) = root {
            self.set_root_dir(root).await?;
        }

        let commands = lsp_execute_commands();

        Ok(InitializeResult {
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Kind(
                    TextDocumentSyncKind::FULL,
                )),
                definition_provider: Some(OneOf::Left(true)),
                references_provider: Some(OneOf::Left(true)),
                hover_provider: Some(HoverProviderCapability::Simple(true)),
                // Client-specific UI code actions should be implemented by the client/extension,
                // not by the LSP server.
                code_action_provider: None,
                execute_command_provider: Some(ExecuteCommandOptions {
                    commands,
                    ..Default::default()
                }),
                experimental: Some(serde_json::json!({
                    "grimoireCss": {"parserApiVersion": 2}
                })),
                ..Default::default()
            },
            server_info: Some(ServerInfo {
                name: "grimoire-css-lsp".to_string(),
                version: Some(env!("CARGO_PKG_VERSION").to_string()),
            }),
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        let banner = format!(
            "Grimoire CSS LSP initialized (v{})",
            env!("CARGO_PKG_VERSION")
        );

        let _ = self
            .client
            .show_message(MessageType::INFO, banner.clone())
            .await;

        let _ = self.client.log_message(MessageType::INFO, banner).await;

        // Register watched-file notifications so cache invalidation works even when files change
        // outside of currently opened editors.
        // NOTE: Use simple glob patterns (no `{a,b}`) for maximum client compatibility.
        let watchers = [
            "grimoire/config/**/*.json",
            "**/*.html",
            "**/*.htm",
            "**/*.js",
            "**/*.jsx",
            "**/*.ts",
            "**/*.tsx",
            "**/*.css",
        ]
        .into_iter()
        .map(|p| FileSystemWatcher {
            glob_pattern: GlobPattern::String(p.to_string()),
            kind: None,
        })
        .collect();

        let opts = DidChangeWatchedFilesRegistrationOptions { watchers };
        let reg = Registration {
            id: "grimoirecss.watch".to_string(),
            method: "workspace/didChangeWatchedFiles".to_string(),
            register_options: Some(serde_json::to_value(opts).unwrap_or(serde_json::Value::Null)),
        };

        let _ = self
            .client
            .send_request::<RegisterCapability>(RegistrationParams {
                registrations: vec![reg],
            })
            .await;

        // Some clients (or setups) might reject dynamic registration; not fatal.
        let _ = self
            .client
            .log_message(
                MessageType::INFO,
                "Registered watched files for cache invalidation",
            )
            .await;
    }

    async fn shutdown(&self) -> JsonRpcResult<()> {
        if let Ok(workspace) = self.workspace().await {
            workspace.close().map_err(to_analysis_error)?;
        }
        Ok(())
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        let Some(path) = Self::uri_to_path(&params.text_document.uri) else {
            return;
        };

        self.update_open_document(
            path,
            i64::from(params.text_document.version),
            params.text_document.text,
            true,
        )
        .await;
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        let Some(path) = Self::uri_to_path(&params.text_document.uri) else {
            return;
        };

        // We're declaring FULL sync, so the last change should contain the full document text.
        let Some(last) = params.content_changes.into_iter().last() else {
            return;
        };

        self.update_open_document(
            path,
            i64::from(params.text_document.version),
            last.text,
            false,
        )
        .await;
    }

    async fn did_save(&self, params: DidSaveTextDocumentParams) {
        // Saving means disk content changed; cached analysis should be invalidated.
        if let Some(path) = Self::uri_to_path(&params.text_document.uri)
            && let Ok(workspace) = self.workspace().await
            && let Err(error) = workspace.invalidate(&[path])
        {
            self.client
                .log_message(MessageType::ERROR, error.to_string())
                .await;
        }
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        let Some(path) = Self::uri_to_path(&params.text_document.uri) else {
            return;
        };

        self.remove_open_document(&path).await;
    }

    async fn did_change_watched_files(&self, params: DidChangeWatchedFilesParams) {
        let paths = params
            .changes
            .iter()
            .filter_map(|change| Self::uri_to_path(&change.uri))
            .collect::<Vec<_>>();
        if let Ok(workspace) = self.workspace().await
            && let Err(error) = workspace.invalidate(&paths)
        {
            self.client
                .log_message(MessageType::ERROR, error.to_string())
                .await;
        }
    }

    async fn goto_definition(
        &self,
        params: GotoDefinitionParams,
    ) -> JsonRpcResult<Option<GotoDefinitionResponse>> {
        let fence = self.workspace().await?;
        let epoch = fence.generation().map_err(to_analysis_error)?;
        let result = async {
            let uri = params.text_document_position_params.text_document.uri;
            let position = params.text_document_position_params.position;

            let Some(file_path) = Self::uri_to_path(&uri) else {
                return Ok(None);
            };

            let Some(entity) = self.resolve_entity_at(&file_path, position).await? else {
                return Ok(None);
            };

            let loc = match entity {
                EntityAtCursor::Scroll(name) => self.find_scroll_definition(&name).await?,
                EntityAtCursor::GrimoireVariable(name) => {
                    self.find_grimoire_variable_definition(&name).await?
                }
            };

            Ok(loc.map(GotoDefinitionResponse::Scalar))
        }
        .await;
        if fence.generation().map_err(to_analysis_error)? != epoch {
            return Err(to_analysis_error(crate::GrimoireCssError::Cancelled));
        }
        result
    }

    async fn references(&self, params: ReferenceParams) -> JsonRpcResult<Option<Vec<Location>>> {
        let fence = self.workspace().await?;
        let epoch = fence.generation().map_err(to_analysis_error)?;
        let result = async {
            let uri = params.text_document_position.text_document.uri;
            let position = params.text_document_position.position;

            let Some(file_path) = Self::uri_to_path(&uri) else {
                return Ok(None);
            };

            let Some(entity) = self.resolve_entity_at(&file_path, position).await? else {
                return Ok(None);
            };

            let root = self
                .root_dir()
                .await
                .ok_or_else(|| JsonRpcError::invalid_params("Missing workspace root"))?;

            let mut locations = Vec::new();

            match entity {
                EntityAtCursor::Scroll(scroll_name) => {
                    let refs = self.cached_refs_scroll(&root, &scroll_name).await?;
                    locations.extend(
                        self.locations(refs.into_iter().map(|r| r.occurrence).collect())
                            .await?
                            .into_iter()
                            .flatten(),
                    );
                }
                EntityAtCursor::GrimoireVariable(var_name) => {
                    let refs = self.cached_refs_grimoire_variable(&root, &var_name).await?;
                    locations.extend(
                        self.locations(refs.into_iter().map(|r| r.occurrence).collect())
                            .await?
                            .into_iter()
                            .flatten(),
                    );
                }
            }

            Ok(Some(locations))
        }
        .await;
        if fence.generation().map_err(to_analysis_error)? != epoch {
            return Err(to_analysis_error(crate::GrimoireCssError::Cancelled));
        }
        result
    }

    async fn hover(&self, params: HoverParams) -> JsonRpcResult<Option<Hover>> {
        let fence = self.workspace().await?;
        let epoch = fence.generation().map_err(to_analysis_error)?;
        let result = async {
            let uri = params.text_document_position_params.text_document.uri;
            let position = params.text_document_position_params.position;

            let Some(file_path) = Self::uri_to_path(&uri) else {
                return Ok(None);
            };

            let Some(found) = self.token_at_position(&file_path, position).await? else {
                return Ok(None);
            };
            let token = &found.token;
            let (start, len) = found.span;
            let root = self
                .root_dir()
                .await
                .ok_or_else(|| JsonRpcError::invalid_params("Missing workspace root"))?;

            let cfg = self.cursor_config(&found).await?;

            // Most specific: `$var`
            if let Some(var) = found.variable() {
                let md = format_grimoire_var_hover_markdown(&cfg, &var);
                if md.is_empty() {
                    return Ok(None);
                }
                return Ok(Some(Hover {
                    contents: HoverContents::Markup(MarkupContent {
                        kind: MarkupKind::Markdown,
                        value: md,
                    }),
                    range: Some(found.range),
                }));
            }

            let Ok(Some(spell)) = Spell::new_with_names(
                token,
                &cfg.shared_spells,
                &cfg.scrolls,
                &cfg.names,
                (start, len),
                None,
            ) else {
                return Ok(None);
            };

            let md = self
                .format_spell_or_scroll_hover_markdown(&root, &cfg, token, &spell)
                .await;
            if md.is_empty() {
                return Ok(None);
            }

            Ok(Some(Hover {
                contents: HoverContents::Markup(MarkupContent {
                    kind: MarkupKind::Markdown,
                    value: md,
                }),
                range: Some(found.range),
            }))
        }
        .await;
        if fence.generation().map_err(to_analysis_error)? != epoch {
            return Err(to_analysis_error(crate::GrimoireCssError::Cancelled));
        }
        result
    }

    async fn code_action(
        &self,
        params: CodeActionParams,
    ) -> JsonRpcResult<Option<CodeActionResponse>> {
        // This server intentionally does not provide client-specific UI actions.
        // Keep hook for future portable edits/refactors if needed.
        let _ = params;
        Ok(None)
    }

    async fn execute_command(
        &self,
        params: ExecuteCommandParams,
    ) -> JsonRpcResult<Option<serde_json::Value>> {
        let fence = self.workspace().await?;
        let epoch = fence.generation().map_err(to_analysis_error)?;

        let result=async {
        let root = self
            .root_dir()
            .await
            .ok_or_else(|| JsonRpcError::invalid_params("Missing workspace root"))?;

        let args: &[serde_json::Value] = &params.arguments;

        match params.command.as_str() {
            "grimoirecss.explorerIndex" => {
                let cfg = self.load_config().await?;

                let mut scrolls: Vec<String> = cfg
                    .scrolls
                    .as_ref()
                    .map(|m| {
                        let mut ks: Vec<String> = m.keys().cloned().collect();
                        ks.sort();
                        ks
                    })
                    .unwrap_or_default();

                scrolls.sort();

                let vars = self.cached_list_grimoire_variables(&root).await?;

                // Functions
                let mut functions: Vec<serde_json::Value> = Vec::new();
                functions.push(serde_json::json!({
                    "name": "mrs",
                    "group": "Sizing",
                    "usage": "mrs(min_max_[min_vw_max_vw])"
                }));
                functions.push(serde_json::json!({
                    "name": "mfs",
                    "group": "Sizing",
                    "usage": "mfs(min_max_[min_vw_max_vw])"
                }));

                for (name, usage) in crate::core::list_spell_color_functions() {
                    functions.push(serde_json::json!({
                        "name": name,
                        "group": "Color",
                        "usage": usage,
                    }));
                }

                functions.sort_by(|a, b| {
                    let ag = a.get("group").and_then(|v| v.as_str()).unwrap_or("");
                    let an = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let bg = b.get("group").and_then(|v| v.as_str()).unwrap_or("");
                    let bn = b.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    (ag, an).cmp(&(bg, bn))
                });

                // Animations
                let mut animations: Vec<serde_json::Value> = Vec::new();
                for name in crate::core::list_builtin_animation_names() {
                    animations.push(serde_json::json!({
                        "name": name,
                        "kind": "built-in",
                        "source_path": serde_json::Value::Null,
                    }));
                }

                let mut custom_names: Vec<String> = cfg.custom_animations.keys().cloned().collect();
                custom_names.sort();
                for name in custom_names {
                    let source_path = root
                        .join("grimoire")
                        .join("animations")
                        .join(format!("{name}.css"))
                        .to_string_lossy()
                        .to_string();

                    animations.push(serde_json::json!({
                        "name": name,
                        "kind": "custom",
                        "source_path": source_path,
                    }));
                }

                animations.sort_by(|a, b| {
                    let ak = a.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                    let an = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let bk = b.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                    let bn = b.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    (ak, an).cmp(&(bk, bn))
                });

                Ok(Some(serde_json::json!({
                    "scrolls": scrolls,
                    "variables": vars,
                    "functions": functions,
                    "animations": animations,
                })))
            }
            "grimoirecss.tokenAt" => {
                let obj=args.first().and_then(|arg|arg.as_object()).ok_or_else(||JsonRpcError::invalid_params("tokenAt expects {uri, position, version}"))?;
                let uri:Url=serde_json::from_value(obj.get("uri").cloned().unwrap_or_default()).map_err(to_jsonrpc)?;
                let position:Position=serde_json::from_value(obj.get("position").cloned().unwrap_or_default()).map_err(to_jsonrpc)?;
                let version=obj.get("version").and_then(|v|v.as_i64()).ok_or_else(||JsonRpcError::invalid_params("tokenAt version must be an integer"))?;
                let path=Self::uri_to_path(&uri).ok_or_else(||JsonRpcError::invalid_params("tokenAt expects a file URI"))?;
                let workspace=self.workspace().await?;
                if workspace.document_version(&path).map_err(to_analysis_error)?!=Some(version){return Err(to_analysis_error(crate::GrimoireCssError::Cancelled))}
                let Some(found)=self.token_at_position(&path,position).await? else{return Ok(None)};
                Ok(Some(serde_json::json!({"token":found.token,"range":found.range,"version":version})))
            }
            "grimoirecss.documentSpells" => {
                // Args: { uri: string }
                let Some(obj) = args.first().and_then(|v| v.as_object()) else {
                    return Err(JsonRpcError::invalid_params(
                        "documentSpells expects first argument: { uri }",
                    ));
                };

                let uri_str = obj.get("uri").and_then(|v| v.as_str()).unwrap_or("");
                if uri_str.is_empty() {
                    return Err(JsonRpcError::invalid_params(
                        "documentSpells expects { uri: string }",
                    ));
                }

                let uri = Url::parse(uri_str).map_err(|_| {
                    JsonRpcError::invalid_params("documentSpells expects a valid file URI")
                })?;
                let Some(file_path) = Self::uri_to_path(&uri) else {
                    return Err(JsonRpcError::invalid_params(
                        "documentSpells expects a file:// URI",
                    ));
                };

                let workspace=self.workspace().await?;
                let path=workspace.document_path(&file_path).map_err(to_analysis_error)?;
                let ranges=self.query(move|snapshot,_|{
                    let mut ranges=Vec::new();let cfg=snapshot.config();
                    if let Some(view)=snapshot.document(&path)? {
                        for item in view.occurrences() {
                            if let Ok(Some(_))=Spell::new_with_names(item.token,&cfg.shared_spells,&cfg.scrolls, &cfg.names,item.byte_span,None){ranges.push(indexed_range(item.range));}
                        }
                    }
                    Ok(ranges)
                }).await?;
                Ok(Some(serde_json::json!(ranges)))
            }
            "grimoirecss.entityDetails" => {
                // Args: { kind: "scroll"|"var"|"function"|"animation", name: string }
                let Some(obj) = args.first().and_then(|v| v.as_object()) else {
                    return Err(JsonRpcError::invalid_params(
                        "entityDetails expects first argument: { kind, name }",
                    ));
                };

                let kind = obj.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                let raw_name = obj.get("name").and_then(|v| v.as_str()).unwrap_or("");
                if kind.is_empty() || raw_name.is_empty() {
                    return Err(JsonRpcError::invalid_params(
                        "entityDetails expects { kind: 'scroll'|'var'|'function'|'animation', name }",
                    ));
                }

                let cfg = self.load_config().await?;
                let project_files=self.query(|snapshot,_|Ok(snapshot.project_sources().map(|(path,_)|path.to_owned()).collect::<std::collections::HashSet<_>>())).await?;
                let config_dir = root.join("grimoire").join("config");
                let is_under_any_input=|file:&Path|std::fs::canonicalize(file).ok().is_some_and(|path|project_files.contains(&path));

                let mut project_locs: Vec<Location> = Vec::new();
                let mut config_locs: Vec<Location> = Vec::new();
                let mut definitions: Vec<Location> = Vec::new();

                let mut css: Option<String> = None;
                let mut captured_css: Option<std::sync::Arc<crate::config::SourceText>> = None;
                let mut value: Option<String> = None;
                let mut usage: Option<String> = None;
                let mut example: Option<String> = None;
                let mut source_path: Option<String> = None;
                let mut animation_kind: Option<String> = None;
                let mut group: Option<String> = None;

                match kind {
                    "scroll" => {
                        let name = raw_name;

                        definitions.extend(self.find_scroll_definitions(name).await?);

                        // References (raw) -> Locations, split into project vs config.
                        let refs = self
                            .cached_refs_scroll(&root, name)
                            .await?;
                        let occurrences=refs.into_iter().map(|r|r.occurrence).collect::<Vec<_>>();
                        let resolved=self.locations(occurrences.clone()).await?;
                        for (occurrence,loc) in occurrences.into_iter().zip(resolved) {
                            let file_path = root.join(&occurrence.file);
                            let Some(loc) = loc else { continue };

                            if file_path.starts_with(&config_dir) {
                                config_locs.push(loc);
                            } else if is_under_any_input(&file_path) {
                                project_locs.push(loc);
                            }
                        }

                        let name=name.to_owned();
                        css = self.model(move|root,_|Analyzer::explain_class_token(root,&name)).await.ok().map(|r|r.css);
                    }
                    "var" => {
                        let name = raw_name.trim_start_matches('$');

                        definitions.extend(self.find_grimoire_variable_definitions(name).await?);

                        let vars = self
                            .cached_list_grimoire_variables(&root)
                            .await?;
                        value = vars
                            .iter()
                            .find(|v| v.name == name)
                            .map(|v| v.value.clone());

                        let refs = self
                            .cached_refs_grimoire_variable(&root, name)
                            .await?;
                        let occurrences=refs.into_iter().map(|r|r.occurrence).collect::<Vec<_>>();
                        let resolved=self.locations(occurrences.clone()).await?;
                        for (occurrence,loc) in occurrences.into_iter().zip(resolved) {
                            let file_path = root.join(&occurrence.file);
                            let Some(loc) = loc else { continue };

                            if file_path.starts_with(&config_dir) {
                                config_locs.push(loc);
                            } else if is_under_any_input(&file_path) {
                                project_locs.push(loc);
                            }
                        }
                    }
                    "function" => {
                        let name = raw_name;

                        // Usage / grouping.
                        match name {
                            "mrs" => {
                                usage = Some("mrs(min_max_[min_vw_max_vw])".to_string());
                                example = Some("font-size:mrs(14px_16px_380px_800px)".to_string());
                                group = Some("fluid".to_string());
                            }
                            "mfs" => {
                                usage = Some("mfs(min_max_[min_vw_max_vw])".to_string());
                                group = Some("fluid".to_string());
                            }
                            _ => {
                                for (func, u) in crate::core::list_spell_color_functions() {
                                    if func == name {
                                        usage = Some(u.to_string());
                                        group = Some("color".to_string());
                                        break;
                                    }
                                }
                            }
                        }

                        // References: find occurrences in project files and in scroll config spell strings.
                        // We treat the whole token as the reference location.
                        let needle = format!("{name}(");
                        project_locs.extend(self.project_matching_locations(vec![needle.clone()]).await?);

                        // Config JSON spell strings.
                        let mut cfg_files: Vec<PathBuf> = Vec::new();
                        let main = root
                            .join("grimoire")
                            .join("config")
                            .join("grimoire.config.json");
                        if main.is_file() {
                            cfg_files.push(main);
                        }
                        let pattern = root
                            .join("grimoire")
                            .join("config")
                            .join("grimoire.*.scrolls.json")
                            .to_string_lossy()
                            .to_string();
                        if let Ok(entries) = glob::glob(&pattern) {
                            for p in entries.flatten() {
                                if p.is_file() {
                                    cfg_files.push(p);
                                }
                            }
                        }
                        cfg_files.sort();
                        cfg_files.dedup();

                        for file_path in cfg_files {
                            let Some(content)=self.read_document(&file_path,true).await? else {continue;};
                            let json: serde_json::Value = match serde_json::from_str(&content) {
                                Ok(v) => v,
                                Err(_) => continue,
                            };

                            let mut search_from: usize = 0;
                            let Some(scrolls) = json.get("scrolls").and_then(|v| v.as_array())
                            else {
                                continue;
                            };

                            let push_match = |raw_spell: &str,
                                              search_from: &mut usize,
                                              out: &mut Vec<Location>|
                             -> Result<(), crate::GrimoireCssError> {
                                if !raw_spell.contains(&needle) {
                                    return Ok(());
                                }
                                let json_string = serde_json::to_string(raw_spell).map_err(|e| {
                                    crate::GrimoireCssError::InvalidInput(format!(
                                        "Failed to encode JSON string for spell: {e}"
                                    ))
                                })?;
                                let mut found = None;
                                if *search_from < content.len()
                                    && let Some(rel) = content[*search_from..].find(&json_string)
                                {
                                    found = Some(*search_from + rel);
                                }
                                if found.is_none() {
                                    found = content.find(&json_string);
                                }
                                let Some(byte_offset) = found else {
                                    return Ok(());
                                };
                                *search_from = byte_offset + json_string.len();
                                let rel = file_path.strip_prefix(&root).unwrap_or(&file_path);
                                let occ = crate::analyzer::TokenOccurrence {
                                    token: raw_spell.to_string(),
                                    file: rel.to_string_lossy().to_string(),
                                    byte_offset,
                                    byte_len: json_string.len(),
                                    line: 1,
                                    column: 1,
                                };
                                if let Some(loc) = location_in_text(&root, &occ, &content) {
                                    out.push(loc);
                                }
                                Ok(())
                            };

                            for scroll in scrolls {
                                if let Some(spells) =
                                    scroll.get("spells").and_then(|v| v.as_array())
                                {
                                    for s in spells.iter().filter_map(|v| v.as_str()) {
                                        let _ = push_match(s, &mut search_from, &mut config_locs);
                                    }
                                }

                                if let Some(obj) =
                                    scroll.get("spellsByArgs").and_then(|v| v.as_object())
                                {
                                    for (_k, arr) in obj {
                                        let Some(spells) = arr.as_array() else {
                                            continue;
                                        };
                                        for s in spells.iter().filter_map(|v| v.as_str()) {
                                            let _ =
                                                push_match(s, &mut search_from, &mut config_locs);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    "animation" => {
                        let name = raw_name;
                        group = Some("animation".to_string());

                        // Usage shown in Details UI.
                        usage = Some(format!(
                            "animation-duration:1s animation-iteration-count:infinite animation-name:{name}"
                        ));

                        let needle_a = format!("animation-name:{name}");
                        let needle_b = format!("g-anim:{name}");

                        // Built-in first
                        if let Some(anim_css) = crate::core::get_builtin_animation_css(name) {
                            animation_kind = Some("built-in".to_string());
                            css = Some(anim_css);
                        } else {
                            // Custom from config
                            if let Some(anim_css) = cfg.custom_animations.get(name) {
                                animation_kind = Some("custom".to_string());
                                captured_css = Some(anim_css.clone());
                                source_path = Some(
                                    root.join("grimoire")
                                        .join("animations")
                                        .join(format!("{name}.css"))
                                        .to_string_lossy()
                                        .to_string(),
                                );

                                // Definition points to the source file.
                                if let Some(p) = source_path
                                    .as_ref()
                                    .and_then(|s| PathBuf::from(s).canonicalize().ok())
                                    && let Ok(uri) = Url::from_file_path(&p)
                                {
                                    definitions.push(Location {
                                        uri,
                                        range: Range {
                                            start: Position {
                                                line: 0,
                                                character: 0,
                                            },
                                            end: Position {
                                                line: 0,
                                                character: 0,
                                            },
                                        },
                                    });
                                }
                            }
                        }

                        // References in project + config spell strings.
                        project_locs.extend(self.project_matching_locations(vec![needle_a.clone(),needle_b.clone()]).await?);

                        let mut cfg_files: Vec<PathBuf> = Vec::new();
                        let main = root
                            .join("grimoire")
                            .join("config")
                            .join("grimoire.config.json");
                        if main.is_file() {
                            cfg_files.push(main);
                        }
                        let pattern = root
                            .join("grimoire")
                            .join("config")
                            .join("grimoire.*.scrolls.json")
                            .to_string_lossy()
                            .to_string();
                        if let Ok(entries) = glob::glob(&pattern) {
                            for p in entries.flatten() {
                                if p.is_file() {
                                    cfg_files.push(p);
                                }
                            }
                        }
                        cfg_files.sort();
                        cfg_files.dedup();

                        for file_path in cfg_files {
                            let Some(content)=self.read_document(&file_path,true).await? else {continue;};
                            let json: serde_json::Value = match serde_json::from_str(&content) {
                                Ok(v) => v,
                                Err(_) => continue,
                            };

                            let mut search_from: usize = 0;
                            let Some(scrolls) = json.get("scrolls").and_then(|v| v.as_array())
                            else {
                                continue;
                            };

                            let push_match = |raw_spell: &str,
                                              search_from: &mut usize,
                                              out: &mut Vec<Location>|
                             -> Result<(), crate::GrimoireCssError> {
                                if !(raw_spell.contains(&needle_a) || raw_spell.contains(&needle_b)) {
                                    return Ok(());
                                }
                                let json_string = serde_json::to_string(raw_spell).map_err(|e| {
                                    crate::GrimoireCssError::InvalidInput(format!(
                                        "Failed to encode JSON string for spell: {e}"
                                    ))
                                })?;
                                let mut found = None;
                                if *search_from < content.len()
                                    && let Some(rel) = content[*search_from..].find(&json_string)
                                {
                                    found = Some(*search_from + rel);
                                }
                                if found.is_none() {
                                    found = content.find(&json_string);
                                }
                                let Some(byte_offset) = found else {
                                    return Ok(());
                                };
                                *search_from = byte_offset + json_string.len();
                                let rel = file_path.strip_prefix(&root).unwrap_or(&file_path);
                                let occ = crate::analyzer::TokenOccurrence {
                                    token: raw_spell.to_string(),
                                    file: rel.to_string_lossy().to_string(),
                                    byte_offset,
                                    byte_len: json_string.len(),
                                    line: 1,
                                    column: 1,
                                };
                                if let Some(loc) = location_in_text(&root, &occ, &content) {
                                    out.push(loc);
                                }
                                Ok(())
                            };

                            for scroll in scrolls {
                                if let Some(spells) =
                                    scroll.get("spells").and_then(|v| v.as_array())
                                {
                                    for s in spells.iter().filter_map(|v| v.as_str()) {
                                        let _ = push_match(s, &mut search_from, &mut config_locs);
                                    }
                                }

                                if let Some(obj) =
                                    scroll.get("spellsByArgs").and_then(|v| v.as_object())
                                {
                                    for (_k, arr) in obj {
                                        let Some(spells) = arr.as_array() else {
                                            continue;
                                        };
                                        for s in spells.iter().filter_map(|v| v.as_str()) {
                                            let _ =
                                                push_match(s, &mut search_from, &mut config_locs);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    _ => {
                        return Err(JsonRpcError::invalid_params(
                            "entityDetails kind must be 'scroll', 'var', 'function' or 'animation'",
                        ));
                    }
                }

                let defs_count = definitions.len();
                let defs_conflict = defs_count > 1;

                Ok(Some(serde_json::json!({
                    "kind": kind,
                    "name": raw_name.trim_start_matches('$'),
                    "definitions": definitions,
                    "definition_conflict": defs_conflict,
                    "refs": {
                        "project": project_locs,
                        "config": config_locs,
                    },
                    "usage_count": {
                        "project": project_locs.len(),
                        "config": config_locs.len(),
                        "total": project_locs.len() + config_locs.len(),
                    },
                    "css": css.as_deref().or_else(|| captured_css.as_ref().map(|text| text.as_str())),
                    "value": value,
                    "usage": usage,
                    "example": example,
                    "source_path": source_path,
                    "animation_kind": animation_kind,
                    "group": group,
                })))
            }

            "grimoirecss.listVars" => {
                let silent = args.first().and_then(|v| v.as_bool()).unwrap_or(false);
                let vars = self.cached_list_grimoire_variables(&root).await?;

                if !silent {
                    let _ = self
                        .client
                        .log_message(
                            MessageType::INFO,
                            format!(
                                "Grimoire variables ({}):\n{}",
                                vars.len(),
                                vars.iter()
                                    .map(|v| format!("${} = {}", v.name, v.value))
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            ),
                        )
                        .await;

                    let _ = self
                        .client
                        .show_message(
                            MessageType::INFO,
                            format!(
                                "GrimoireCSS: {} variable(s) (see Output → 'Grimoire CSS Server (...)')",
                                vars.len()
                            ),
                        )
                        .await;
                }

                Ok(Some(serde_json::to_value(vars).map_err(to_jsonrpc)?))
            }

            "grimoirecss.explain" => {
                let token = args.first().and_then(|v| v.as_str()).unwrap_or("");
                let silent = args.get(1).and_then(|v| v.as_bool()).unwrap_or(false);

                if token.is_empty() {
                    return Err(JsonRpcError::invalid_params(
                        "explain expects first argument: token",
                    ));
                }

                let token=token.to_owned();
                let res = self.model(move|root,_|Analyzer::explain_class_token(root,&token)).await?;
                let token = &res.class_token;

                let expanded = if res.expanded_spells.is_empty() {
                    "(none)".to_string()
                } else {
                    res.expanded_spells.join("\n")
                };

                if !silent {
                    let _ = self
                        .client
                        .log_message(
                            MessageType::INFO,
                            format!(
                                "Explain token: `{token}`\nExpanded spells:\n{expanded}\n\nCSS:\n{}",
                                res.css
                            ),
                        )
                        .await;

                    let _ = self
                        .client
                        .show_message(
                            MessageType::INFO,
                            "GrimoireCSS: explain done (see Output → 'Grimoire CSS Server (...)')"
                                .to_string(),
                        )
                        .await;
                }

                Ok(Some(serde_json::to_value(res).map_err(to_jsonrpc)?))
            }

            "grimoirecss.refs" => {
                let query = args.first().and_then(|v| v.as_str()).unwrap_or("");
                let silent = args.get(1).and_then(|v| v.as_bool()).unwrap_or(false);

                if query.is_empty() {
                    return Err(JsonRpcError::invalid_params(
                        "refs expects first argument: query",
                    ));
                }

                let target=query.to_owned();
                let result=self.query(move|snapshot,_|Analyzer::refs_snapshot(snapshot,&target)).await?;
                if !silent {let _=self.client.log_message(MessageType::INFO,format!("Refs for '{query}' computed")).await;}
                Ok(Some(result))
            }

            "grimoirecss.stats" => {
                // Prefer object args: { group?, top?, token?, silent? }
                let mut group: String = String::new();
                let mut top: usize = 30;
                let mut token: Option<String> = None;
                let mut silent: bool = false;

                if let Some(obj) = args.first().and_then(|v| v.as_object()) {
                    if let Some(g) = obj.get("group").and_then(|v| v.as_str()) {
                        group = g.to_string();
                    }
                    if let Some(t) = obj.get("top").and_then(|v| v.as_u64()) {
                        top = t as usize;
                    }
                    if let Some(tok) = obj.get("token").and_then(|v| v.as_str()) {
                        token = Some(tok.to_string());
                    }
                    if let Some(s) = obj.get("silent").and_then(|v| v.as_bool()) {
                        silent = s;
                    }
                } else {
                    if let Some(first) = args.first().and_then(|v| v.as_str()) {
                        // Back-compat and convenience:
                        // - if first arg is a known group, treat it as `group`
                        // - otherwise treat it as `token`
                        match first {
                            "spells" | "scrolls" | "vars" => group = first.to_string(),
                            _ => token = Some(first.to_string()),
                        }
                    }
                    if let Some(t) = args.get(1).and_then(|v| v.as_u64()) {
                        top = t as usize;
                    }
                    // Only read explicit token from arg #2 if arg #0 was a group.
                    if token.is_none()
                        && let Some(tok) = args.get(2).and_then(|v| v.as_str())
                    {
                        token = Some(tok.to_string());
                    }
                    if let Some(s) = args.get(3).and_then(|v| v.as_bool()) {
                        silent = s;
                    }
                }

                let result=self.query(move|snapshot,_|Analyzer::stats_snapshot(snapshot,if group.is_empty(){None}else{Some(&group)},token.as_deref(),top)).await?;
                if !silent {let _=self.client.log_message(MessageType::INFO,"Stats computed".to_owned()).await;}
                Ok(Some(result))
            }

            "grimoirecss.dryCandidates" => {
                let min_support = args
                    .first()
                    .and_then(|v| v.as_u64())
                    .map(|v| v as usize)
                    .unwrap_or(2);
                let min_items = args
                    .get(1)
                    .and_then(|v| v.as_u64())
                    .map(|v| v as usize)
                    .unwrap_or(2);
                let silent = args.get(2).and_then(|v| v.as_bool()).unwrap_or(false);

                let res =
                    self.query(move|snapshot,cancel|Analyzer::dry_candidates_snapshot_cancellable(snapshot,min_support,min_items,cancel)).await?;

                let mut msg = String::new();
                msg.push_str(&format!(
                    "DRY candidates (min_support={min_support}, min_items={min_items})\nFiles scanned: {}\nClass occurrences: {}\n\n",
                    res.files_scanned, res.class_occurrences
                ));

                for c in res.candidates.iter().take(30) {
                    msg.push_str(&format!(
                        "support={} tokens={}\n",
                        c.support,
                        c.tokens.join(" ")
                    ));
                    for occ in c.occurrences.iter().take(10) {
                        msg.push_str(&format!("  - {}:{}:{}\n", occ.file, occ.line, occ.column));
                    }
                    msg.push('\n');
                }

                if !silent {
                    let _ = self.client.log_message(MessageType::INFO, msg).await;
                    let _ = self
                        .client
                        .show_message(
                            MessageType::INFO,
                            "GrimoireCSS: DRY candidates ready (see Output → 'Grimoire CSS Server (...)')"
                                .to_string(),
                        )
                        .await;
                }

                Ok(Some(serde_json::to_value(res).map_err(to_jsonrpc)?))
            }

            "grimoirecss.dryCreateScroll" => {
                // Args: { scrollName: string, tokens: string[] }
                let Some(obj) = args.first().and_then(|v| v.as_object()) else {
                    return Err(JsonRpcError::invalid_params(
                        "dryCreateScroll expects first argument: { scrollName, tokens }",
                    ));
                };

                let scroll_name = obj
                    .get("scrollName")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                let tokens_val = obj.get("tokens");
                let tokens_arr = tokens_val
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let mut candidate_tokens: Vec<String> = tokens_arr
                    .into_iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect();

                if scroll_name.is_empty() || candidate_tokens.is_empty() {
                    return Err(JsonRpcError::invalid_params(
                        "dryCreateScroll expects non-empty { scrollName, tokens[] }",
                    ));
                }

                // Conservative validation: scroll names match existing grammar.
                if !scroll_name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
                {
                    return Err(JsonRpcError::invalid_params(
                        "dryCreateScroll.scrollName must be [A-Za-z0-9_.-]",
                    ));
                }

                candidate_tokens.sort();
                candidate_tokens.dedup();

                let summary = self.model(|root,_|Analyzer::config_summary(root)).await?;

                // Load current config (before applying edits) so we can expand candidate tokens
                // into actual property spells for the new scroll definition.
                let cfg = self.load_config().await?;

                let (extends_scrolls, expanded_scroll_spells) =
                    partition_dry_candidate_tokens_for_new_scroll(&cfg, &candidate_tokens)?;

                let config_path = if Path::new(&summary.config_path).is_absolute() {
                    PathBuf::from(&summary.config_path)
                } else {
                    root.join(&summary.config_path)
                };

                // Update config JSON: append scroll to main config.
                let config_content = self.read_document_text(&config_path).await?;
                let mut json: serde_json::Value =
                    serde_json::from_str(&config_content).map_err(to_jsonrpc)?;

                // Ensure scrolls array exists.
                if json.get("scrolls").is_none() || json.get("scrolls").is_some_and(|v| v.is_null())
                {
                    json["scrolls"] = serde_json::Value::Array(Vec::new());
                }

                let scrolls = json
                    .get_mut("scrolls")
                    .and_then(|v| v.as_array_mut())
                    .ok_or_else(|| {
                        JsonRpcError::invalid_params("config.scrolls must be an array")
                    })?;

                if scrolls.iter().any(|s| {
                    s.get("name")
                        .and_then(|v| v.as_str())
                        .is_some_and(|n| n == scroll_name)
                }) {
                    return Err(JsonRpcError::invalid_params(format!(
                        "Scroll '{scroll_name}' already exists"
                    )));
                }

                let mut new_scroll = serde_json::json!({
                    "name": scroll_name,
                    "spells": expanded_scroll_spells,
                });

                if !extends_scrolls.is_empty() {
                    new_scroll["extends"] = serde_json::Value::Array(
                        extends_scrolls
                            .into_iter()
                            .map(serde_json::Value::String)
                            .collect(),
                    );
                }

                scrolls.push(new_scroll);

                let new_config = serde_json::to_string_pretty(&json)
                    .map(|s| format!("{s}\n"))
                    .map_err(to_jsonrpc)?;

                let mut changes: HashMap<Url, Vec<TextEdit>> = HashMap::new();

                // Whole-file replace for config (keeps implementation simple and deterministic).
                let uri = Url::from_file_path(&config_path).map_err(|_| {
                    to_jsonrpc(format!(
                        "Failed to create file URI for config path: {}",
                        config_path.display()
                    ))
                })?;
                let end_pos = offset_to_position_utf16(&config_content, config_content.len())
                    .unwrap_or(Position {
                        line: 0,
                        character: 0,
                    });
                changes.entry(uri).or_default().push(TextEdit {
                    range: Range {
                        start: Position {
                            line: 0,
                            character: 0,
                        },
                        end: end_pos,
                    },
                    new_text: new_config,
                });

                // Selection and ranges come from the same admitted core groups as DRY.
                let selected=candidate_tokens.clone();
                let selected_groups=self.query(move|snapshot,cancel|{
                    let cfg=snapshot.config();let mut selected_files=Vec::new();
                    for (path,view) in snapshot.project_sources(){
                        cancel.control().check()?;
                        let view=view.map_err(|message|crate::GrimoireCssError::InvalidInput(message.to_owned()))?;
                        let mut groups=Vec::new();
                        for group in view.groups(){
                            let mut tokens=Vec::new();
                            for item in group.tokens(){if Spell::new_with_names(item.token,&cfg.shared_spells,&cfg.scrolls, &cfg.names,item.byte_span,None)?.is_some(){tokens.push(item.token.to_owned());}}
                            tokens.sort();tokens.dedup();
                            if !tokens.is_empty() && selected.iter().all(|token|tokens.binary_search(token).is_ok()){groups.push((group.byte_span(),indexed_range(group.range())));}
                        }
                        if !groups.is_empty(){selected_files.push((path.to_owned(),groups));}
                    }Ok(selected_files)
                }).await?;
                let canonical_root = self.workspace().await?.root().to_owned();
                for (file_path,groups) in selected_groups {
                    let content=self.read_document_text(&file_path).await?;
                    let display_path = file_path.strip_prefix(&canonical_root).map_or_else(|_| file_path.clone(), |relative| root.join(relative));
                    let mut edits_for_file=Vec::new();
                    for ((value_start,value_len),range) in groups {
                        // Rewrite the entire attribute value to avoid leaving extra whitespace.
                        let value_end = value_start + value_len;
                        if value_end > content.len() {
                            continue;
                        }

                        let mut inserted = false;
                        let mut rebuilt: Vec<String> = Vec::new();

                        // Use the original token order (including non-spell tokens) but remove
                        // candidate tokens, replacing them with a single scroll invocation.
                        //
                        // `toks` only contains spell-like tokens, but we still want to preserve
                        // any other class tokens in the attribute value. We can derive the full
                        // token list from the value slice.
                        let original_value = &content[value_start..value_end];
                        for part in original_value.split_whitespace() {
                            if part.is_empty() {
                                continue;
                            }

                            if candidate_tokens.binary_search(&part.to_string()).is_ok() {
                                if !inserted {
                                    rebuilt.push(scroll_name.to_string());
                                    inserted = true;
                                }
                                continue;
                            }

                            rebuilt.push(part.to_string());
                        }

                        if !inserted {
                            continue;
                        }

                        edits_for_file.push(TextEdit {range,new_text:rebuilt.join(" ")});
                    }

                    if !edits_for_file.is_empty()
                        && let Ok(uri) = Url::from_file_path(&display_path)
                    {
                        changes.entry(uri).or_default().extend(edits_for_file);
                    }
                }

                let edit = WorkspaceEdit {
                    changes: Some(changes),
                    document_changes: None,
                    change_annotations: None,
                };

                Ok(Some(serde_json::to_value(edit).map_err(to_jsonrpc)?))
            }
            "grimoirecss.listScrolls" => {
                let silent = args.first().and_then(|v| v.as_bool()).unwrap_or(false);
                let cfg = self.load_config().await?;
                let mut items: Vec<serde_json::Value> = Vec::new();

                if let Some(scrolls) = &cfg.scrolls {
                    let mut names: Vec<String> = scrolls.keys().cloned().collect();
                    names.sort();

                    for name in names {
                        let def = scrolls.get(&name);
                        let spells_len = def.map(|d| d.spells.len()).unwrap_or(0);
                        let spells_preview: Vec<String> =
                            def.map(|d| d.spells.clone()).unwrap_or_default();

                        let overloads: Vec<String> = def
                            .and_then(|d| d.spells_by_args.as_ref())
                            .map(|m| {
                                let mut ks: Vec<String> = m.keys().cloned().collect();
                                ks.sort();
                                ks
                            })
                            .unwrap_or_default();

                        let overload_spells_preview = def
                            .and_then(|d| d.spells_by_args.as_ref())
                            .map(|m| {
                                let mut ks: Vec<String> = m.keys().cloned().collect();
                                ks.sort();

                                let mut obj = serde_json::Map::new();
                                for k in ks {
                                    let v = m.get(&k).cloned().unwrap_or_default();
                                    obj.insert(
                                        k,
                                        serde_json::Value::Array(
                                            v.into_iter().map(serde_json::Value::String).collect(),
                                        ),
                                    );
                                }
                                serde_json::Value::Object(obj)
                            })
                            .unwrap_or(serde_json::Value::Null);

                        let loc = self.find_scroll_definition(&name).await.ok().flatten();
                        let loc_json = loc.as_ref().map(|l| {
                            serde_json::json!({
                                "uri": l.uri.to_string(),
                                "line": (l.range.start.line + 1),
                                "character": (l.range.start.character + 1)
                            })
                        });

                        items.push(serde_json::json!({
                            "name": name,
                            "spells": spells_len,
                            "spellsPreview": spells_preview,
                            "overloads": overloads,
                            "overloadSpellsPreview": overload_spells_preview,
                            "location": loc_json
                        }));
                    }
                }

                if !silent {
                    let preview = items
                        .iter()
                        .map(|v| {
                            let name = v
                                .get("name")
                                .and_then(|x| x.as_str())
                                .unwrap_or("(unknown)");
                            let spells = v.get("spellsPreview");
                            let spells_s = spells
                                .and_then(|x| x.as_array())
                                .map(|arr| {
                                    arr.iter()
                                        .filter_map(|x| x.as_str())
                                        .collect::<Vec<_>>()
                                        .join(" ")
                                })
                                .unwrap_or_default();

                            let overloads = v
                                .get("overloads")
                                .and_then(|x| x.as_array())
                                .map(|arr| {
                                    arr.iter()
                                        .filter_map(|x| x.as_str())
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                })
                                .unwrap_or_default();

                            if overloads.is_empty() {
                                format!("- {name}\n  spells: {spells_s}")
                            } else {
                                format!("- {name}\n  spells: {spells_s}\n  overloads: {overloads}")
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n");

                    let _ = self
                        .client
                        .log_message(
                            MessageType::INFO,
                            format!("Scrolls ({}):\n{}", items.len(), preview),
                        )
                        .await;

                    let _ = self
                        .client
                        .show_message(
                            MessageType::INFO,
                            "GrimoireCSS: scroll list ready (see Output → 'Grimoire CSS Server (...)')"
                                .to_string(),
                        )
                        .await;
                }

                Ok(Some(serde_json::json!({"scrolls": items})))
            }
            "grimoirecss.index" => {
                let top = args
                    .first()
                    .and_then(|v| v.as_u64())
                    .map(|v| v as usize)
                    .unwrap_or(50);

                let res = self.query(move|snapshot,_|Analyzer::index_snapshot(snapshot,top)).await?;

                let top_spells = res
                    .top_expanded_spells
                    .iter()
                    .map(|s| format!("{} × {}", s.spell, s.count))
                    .collect::<Vec<_>>()
                    .join("\n");

                let _ = self
                    .client
                    .log_message(
                        MessageType::INFO,
                        format!(
                            "Index workspace\nFiles scanned: {}\nToken occurrences: {}\nScroll refs: {}\n\nTop {top} expanded spells:\n{top_spells}",
                            res.files_scanned,
                            res.token_occurrences,
                            res.scroll_references.len(),
                        ),
                    )
                    .await;

                let _ = self
                    .client
                    .show_message(
                        MessageType::INFO,
                        format!(
                            "GrimoireCSS: index done ({} files, {} tokens). See Output for details.",
                            res.files_scanned,
                            res.token_occurrences,
                        ),
                    )
                    .await;
                Ok(Some(serde_json::to_value(res).map_err(to_jsonrpc)?))
            }
            "grimoirecss.lint" => {
                let silent = args.first().and_then(|v| v.as_bool()).unwrap_or(false);
                let res = self.cached_lint(&root).await?;

                let lines = res
                    .errors
                    .iter()
                    .map(|m| format!("error {}: {}", m.code, m.message))
                    .chain(
                        res.warnings
                            .iter()
                            .map(|m| format!("warning {}: {}", m.code, m.message)),
                    )
                    .chain(
                        res.notes
                            .iter()
                            .map(|m| format!("note {}: {}", m.code, m.message)),
                    )
                    .collect::<Vec<_>>()
                    .join("\n");

                if !silent {
                    let _ = self
                        .client
                        .log_message(
                            MessageType::INFO,
                            format!(
                                "Lint workspace\nErrors: {}\nWarnings: {}\nNotes: {}\n\n{}",
                                res.errors.len(),
                                res.warnings.len(),
                                res.notes.len(),
                                lines
                            ),
                        )
                        .await;

                    let _ = self
                        .client
                        .show_message(
                            MessageType::INFO,
                            format!(
                                "GrimoireCSS: lint done ({} errors, {} warnings). See Output for details.",
                                res.errors.len(),
                                res.warnings.len()
                            ),
                        )
                        .await;
                }
                Ok(Some(serde_json::to_value(res).map_err(to_jsonrpc)?))
            }
            "grimoirecss.configSummary" => {
                let silent = args.first().and_then(|v| v.as_bool()).unwrap_or(false);
                let res = self.model(|root,_|Analyzer::config_summary(root)).await?;

                if !silent {
                    let _ = self
                        .client
                        .log_message(
                            MessageType::INFO,
                            format!(
                                "Config summary\nprojects={} scrolls={} variables={} shared_spells={} custom_animations={} css_custom_properties={}\nconfig_path={}",
                                res.projects.len(),
                                res.scrolls.len(),
                                res.variables.len(),
                                res.shared_spells.len(),
                                res.custom_animations.len(),
                                res.css_custom_properties.len(),
                                res.config_path,
                            ),
                        )
                        .await;
                }

                Ok(Some(serde_json::to_value(res).map_err(to_jsonrpc)?))
            }
            _ => Err(JsonRpcError::method_not_found()),
        }
        }.await;
        {
            if fence.generation().map_err(to_analysis_error)? != epoch {
                return Err(to_analysis_error(crate::GrimoireCssError::Cancelled));
            }
        }
        result
    }
}

impl Backend {
    async fn format_spell_or_scroll_hover_markdown(
        &self,
        _root: &Path,
        cfg: &Arc<crate::config::ConfigFs>,
        token: &str,
        spell: &Spell,
    ) -> String {
        let _token_inline = format!("`{}`", token);

        if let Some(scroll_spells) = &spell.scroll_spells
            && !spell.component().is_empty()
        {
            let _scroll_name = spell.component();
            let _args_count = if spell.component_target().is_empty() {
                0
            } else {
                spell.component_target().split('_').count()
            };

            let mut out = String::new();

            if let Some(css) = self.try_explain_css_for_token(cfg, token).await {
                out.push_str("```css\n");
                out.push_str(&css);
                if !css.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str("```\n\n");
            } else {
                let decls = scroll_spells
                    .iter()
                    .flat_map(spell_to_css_declarations)
                    .collect::<Vec<String>>();
                if !decls.is_empty() {
                    out.push_str("```css\n");
                    for d in decls {
                        out.push_str(&d);
                        out.push('\n');
                    }
                    out.push_str("```\n\n");
                }
            }

            return out;
        }

        // Template spell.
        if let Some(_expanded) = &spell.scroll_spells {
            let mut out = String::new();

            if let Some(css) = self.try_explain_css_for_token(cfg, token).await {
                out.push_str("```css\n");
                out.push_str(&css);
                if !css.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str("```\n\n");
            }

            return out;
        }

        // Plain spell.
        let mut out = String::new();

        // If this token is a real class token, we can compile and show actual CSS.
        if let Some(css) = self.try_explain_css_for_token(cfg, token).await {
            out.push_str("```css\n");
            out.push_str(&css);
            if !css.ends_with('\n') {
                out.push('\n');
            }
            out.push_str("```\n\n");
        } else {
            let decls = spell_to_css_declarations(spell);
            if !decls.is_empty() {
                out.push_str("```css\n");
                for d in decls {
                    out.push_str(&d);
                    out.push('\n');
                }
                out.push_str("```\n\n");
            }
        }

        out
    }

    async fn try_explain_css_for_token(
        &self,
        config: &Arc<crate::config::ConfigFs>,
        token: &str,
    ) -> Option<String> {
        let config = config.clone();
        let token = token.to_owned();
        self.model(move |_, _| Analyzer::explain_class_token_with_config(&config, &token))
            .await
            .ok()
            .map(|result| result.css)
    }
}

fn spell_to_css_declarations(spell: &Spell) -> Vec<String> {
    let component = spell.component();
    let target = spell.component_target();
    if component.is_empty() || target.is_empty() {
        return vec![];
    }

    // Prefer mapped full property name (handles abbreviations).
    let prop = crate::component::get_css_property(component).unwrap_or(component);
    vec![format!("{prop}: {target};")]
}

fn format_grimoire_var_hover_markdown(cfg: &crate::config::ConfigFs, name: &str) -> String {
    let Some(vars) = &cfg.variables else {
        return String::new();
    };

    let Some((_, value)) = vars.iter().find(|(k, _)| k == name) else {
        return String::new();
    };

    let mut out = String::new();

    out.push_str(value);
    out
}

fn extract_json_string_literal_at_byte_offset(
    content: &str,
    byte_offset: usize,
) -> Option<(String, usize, usize)> {
    if byte_offset >= content.len() {
        return None;
    }

    let bytes = content.as_bytes();

    // Find opening quote to the left (unescaped).
    let mut start_quote: Option<usize> = None;
    let mut i = byte_offset;
    while i > 0 {
        i -= 1;
        if bytes[i] == b'"' {
            let mut backslashes = 0usize;
            let mut j = i;
            while j > 0 {
                j -= 1;
                if bytes[j] == b'\\' {
                    backslashes += 1;
                } else {
                    break;
                }
            }
            if backslashes.is_multiple_of(2) {
                start_quote = Some(i);
                break;
            }
        }
    }

    let start_quote = start_quote?;

    // Find closing quote to the right (unescaped).
    let mut end_quote: Option<usize> = None;
    let mut k = start_quote + 1;
    while k < bytes.len() {
        if bytes[k] == b'"' {
            let mut backslashes = 0usize;
            let mut j = k;
            while j > start_quote {
                j -= 1;
                if bytes[j] == b'\\' {
                    backslashes += 1;
                } else {
                    break;
                }
                if j == 0 {
                    break;
                }
            }
            if backslashes.is_multiple_of(2) {
                end_quote = Some(k);
                break;
            }
        }
        k += 1;
    }

    let end_quote = end_quote?;

    // Ensure the cursor is actually inside the string.
    if byte_offset <= start_quote || byte_offset >= end_quote {
        return None;
    }

    let literal = &content[start_quote..=end_quote];
    let decoded: String = serde_json::from_str(literal).ok()?;

    // Return range excluding quotes.
    let start = start_quote + 1;
    let len = end_quote.saturating_sub(start_quote + 1);
    Some((decoded, start, len))
}

fn json_decoded_cursor(raw: &str, cursor: usize) -> Option<usize> {
    let bytes = raw.as_bytes();
    let mut offset = 0;
    let mut decoded = 0;
    while offset < raw.len() {
        let (step, width) = if bytes[offset] == b'\\' {
            if *bytes.get(offset + 1)? == b'u' {
                let high = u16::from_str_radix(raw.get(offset + 2..offset + 6)?, 16).ok()?;
                if (0xd800..=0xdbff).contains(&high) {
                    if raw.get(offset + 6..offset + 8)? != "\\u" {
                        return None;
                    }
                    let low = u16::from_str_radix(raw.get(offset + 8..offset + 12)?, 16).ok()?;
                    if !(0xdc00..=0xdfff).contains(&low) {
                        return None;
                    }
                    (12, 4)
                } else {
                    (6, char::from_u32(high as u32)?.len_utf8())
                }
            } else {
                (2, 1)
            }
        } else {
            let width = raw.get(offset..)?.chars().next()?.len_utf8();
            (width, width)
        };
        if cursor < offset + step {
            return Some(decoded);
        }
        offset += step;
        decoded += width;
    }
    (cursor == raw.len()).then_some(decoded)
}

fn extract_dollar_identifier_at(content: &str, byte_offset: usize) -> Option<String> {
    extract_prefixed_identifier_at(content, byte_offset, '$')
        .map(|s| s.trim_start_matches('$').to_string())
}

fn extract_prefixed_identifier_at(
    content: &str,
    byte_offset: usize,
    prefix_char: char,
) -> Option<String> {
    if byte_offset >= content.len() {
        return None;
    }

    let is_ident = |ch: char| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-';

    // Walk left to find start of ident or prefix.
    let mut start = byte_offset;
    while start > 0 {
        let prev = content[..start].chars().next_back()?;
        if is_ident(prev) || prev == prefix_char {
            start = start.saturating_sub(prev.len_utf8());
            continue;
        }
        break;
    }

    // Walk right to end of ident.
    let mut end = byte_offset;
    if let Some(ch) = content[byte_offset..].chars().next() {
        end = byte_offset + ch.len_utf8();
    }
    while end < content.len() {
        let ch = content[end..].chars().next()?;
        if is_ident(ch) {
            end += ch.len_utf8();
        } else {
            break;
        }
    }

    let slice = &content[start..end];
    // Find the nearest prefix within slice that starts an identifier.
    if let Some(pos) = slice.rfind(prefix_char) {
        let s = &slice[pos..];
        if s.len() >= 2 {
            return Some(s.to_string());
        }
    }

    None
}

fn location_in_text(
    root: &Path,
    occ: &crate::analyzer::TokenOccurrence,
    content: &str,
) -> Option<Location> {
    let abs = root.join(&occ.file);
    let uri = Url::from_file_path(&abs).ok()?;
    let start = occ.byte_offset;
    let end = occ.byte_offset.saturating_add(occ.byte_len);

    let start_pos = offset_to_position_utf16(content, start)?;
    let end_pos = offset_to_position_utf16(content, end)?;

    Some(Location {
        uri,
        range: Range {
            start: start_pos,
            end: end_pos,
        },
    })
}

fn text_range(content: &str, start: usize, len: usize) -> Option<Range> {
    Some(Range {
        start: offset_to_position_utf16(content, start)?,
        end: offset_to_position_utf16(content, start.checked_add(len)?)?,
    })
}

fn indexed_range(range: crate::IndexedRange) -> Range {
    Range {
        start: Position::new(range.start.line, range.start.utf16_column),
        end: Position::new(range.end.line, range.end.utf16_column),
    }
}
fn to_analysis_error(error: crate::GrimoireCssError) -> JsonRpcError {
    if matches!(error, crate::GrimoireCssError::Cancelled) {
        JsonRpcError {
            code: tower_lsp::jsonrpc::ErrorCode::RequestCancelled,
            message: "cancelled".into(),
            data: None,
        }
    } else {
        to_jsonrpc(error)
    }
}

fn to_jsonrpc<E: std::fmt::Display>(e: E) -> JsonRpcError {
    let message = e.to_string();
    let mut err = JsonRpcError::internal_error();
    err.message = message.clone().into();
    err.data = Some(serde_json::json!({"error": message}));
    err
}

fn partition_dry_candidate_tokens_for_new_scroll(
    cfg: &crate::config::ConfigFs,
    candidate_tokens: &[String],
) -> Result<(Vec<String>, Vec<String>), JsonRpcError> {
    // We always emit extracted content into `spells`.
    //
    // Rationale:
    // - `extends` supports only plain scroll names (no args / no prefixes), which makes extraction
    //   logic surprising when a cluster mixes `box` and `hover:box:4px`.
    // - With nested scroll invocations supported in scroll spell lists, keeping invocations in
    //   `spells` is both simpler and safer.
    let mut spells: Vec<String> = Vec::new();
    let mut seen_spells: std::collections::HashSet<String> = std::collections::HashSet::new();

    for t in candidate_tokens {
        let parsed = Spell::new_with_names(
            t,
            &cfg.shared_spells,
            &cfg.scrolls,
            &cfg.names,
            (0, 0),
            None,
        );
        let Ok(Some(_)) = parsed else {
            continue;
        };

        // Keep prefixes and arguments as the author wrote them.
        let out = t.clone();

        if seen_spells.insert(out.clone()) {
            spells.push(out);
        }
    }

    if spells.is_empty() {
        return Err(JsonRpcError::invalid_params(
            "dryCreateScroll: candidate tokens produced no spells",
        ));
    }

    Ok((Vec::new(), spells))
}

fn find_scroll_name_value_in_scrolls_array(
    content: &str,
    scroll_name: &str,
) -> Option<(usize, usize)> {
    let (_, (arr_start, arr_end)) = find_field_value_array_range(content, "scrolls")?;

    // Iterate top-level objects within the array.
    let mut i = arr_start;
    while i < arr_end {
        // Find next object start.
        let bytes = content.as_bytes();
        while i < arr_end {
            let b = bytes[i];
            if b == b'{' {
                break;
            }
            i += 1;
        }
        if i >= arr_end {
            break;
        }

        let obj_start = i;
        let obj_end = find_matching_brace(content, obj_start)?;

        if let Some(found) = find_object_member_value_string_in_range(
            content,
            obj_start,
            obj_end,
            "name",
            scroll_name,
        ) {
            return Some(found);
        }

        i = obj_end;
    }

    None
}

fn find_object_member_value_string_in_range(
    content: &str,
    obj_start: usize,
    obj_end: usize,
    member_key: &str,
    wanted_value: &str,
) -> Option<(usize, usize)> {
    let mut i = obj_start;
    while i < obj_end {
        let (_key_start, key_end, key_value) = next_json_string(content, i, obj_end)?;

        if key_value == member_key {
            let mut j = key_end;
            skip_ws(content, &mut j, obj_end);
            if j >= obj_end || content.as_bytes().get(j) != Some(&b':') {
                i = key_end;
                continue;
            }
            j += 1;
            skip_ws(content, &mut j, obj_end);

            let (val_start, val_end, val_value) = next_json_string(content, j, obj_end)?;
            if val_value == wanted_value {
                // return range of the quoted value string
                return Some((val_start, val_end));
            }

            i = val_end;
            continue;
        }

        i = key_end;
    }

    None
}

fn find_object_member_key_in_named_object(
    content: &str,
    object_field_name: &str,
    wanted_key: &str,
) -> Option<(usize, usize)> {
    let (_, (obj_start, obj_end)) = find_field_value_object_range(content, object_field_name)?;
    find_object_member_key_in_range(content, obj_start, obj_end, wanted_key)
}

fn find_object_member_key_in_range(
    content: &str,
    obj_start: usize,
    obj_end: usize,
    wanted_key: &str,
) -> Option<(usize, usize)> {
    let wanted = serde_json::to_string(wanted_key).ok()?;
    let mut i = obj_start;
    while i < obj_end {
        let Some((s_start, s_end, s_value)) = next_json_string(content, i, obj_end) else {
            break;
        };
        // Check if this string equals the wanted key AND is used as an object member key:
        //   "key" : <value>
        if s_value == wanted_key {
            let mut j = s_end;
            skip_ws(content, &mut j, obj_end);
            if j < obj_end && content.as_bytes().get(j) == Some(&b':') {
                // Return range covering the quoted key.
                // Use the already-found JSON string boundaries, not a substring search.
                // (s_start..s_end) includes the quotes.
                let _ = wanted; // keep in sync if we ever change encoding strategy
                return Some((s_start, s_end));
            }
        }
        i = s_end;
    }
    None
}

fn find_field_value_object_range(
    content: &str,
    field_name: &str,
) -> Option<(usize, (usize, usize))> {
    find_field_value_object_range_from(content, field_name, 0)
}

fn find_field_value_object_range_from(
    content: &str,
    field_name: &str,
    start_from: usize,
) -> Option<(usize, (usize, usize))> {
    let bytes = content.as_bytes();

    let mut i = start_from;
    while i < content.len() {
        // Find next string.
        let (s_start, s_end, s_value) = next_json_string(content, i, content.len())?;
        i = s_end;

        if s_value != field_name {
            continue;
        }

        // Ensure it's a member key: "field" : { ... }
        let mut j = s_end;
        skip_ws(content, &mut j, content.len());
        if bytes.get(j) != Some(&b':') {
            continue;
        }
        j += 1;
        skip_ws(content, &mut j, content.len());

        if bytes.get(j) != Some(&b'{') {
            continue;
        }

        let obj_start = j;
        let obj_end = find_matching_brace(content, obj_start)?;
        return Some((s_start, (obj_start, obj_end)));
    }
    None
}

fn find_field_value_array_range(
    content: &str,
    field_name: &str,
) -> Option<(usize, (usize, usize))> {
    find_field_value_array_range_from(content, field_name, 0)
}

fn find_field_value_array_range_from(
    content: &str,
    field_name: &str,
    start_from: usize,
) -> Option<(usize, (usize, usize))> {
    let bytes = content.as_bytes();

    let mut i = start_from;
    while i < content.len() {
        let (s_start, s_end, s_value) = next_json_string(content, i, content.len())?;
        i = s_end;

        if s_value != field_name {
            continue;
        }

        let mut j = s_end;
        skip_ws(content, &mut j, content.len());
        if bytes.get(j) != Some(&b':') {
            continue;
        }
        j += 1;
        skip_ws(content, &mut j, content.len());

        if bytes.get(j) != Some(&b'[') {
            continue;
        }

        let arr_start = j;
        let arr_end = find_matching_bracket(content, arr_start)?;
        return Some((s_start, (arr_start, arr_end)));
    }
    None
}

fn skip_ws(content: &str, i: &mut usize, end: usize) {
    while *i < end {
        let b = content.as_bytes()[*i];
        if b == b' ' || b == b'\n' || b == b'\r' || b == b'\t' {
            *i += 1;
        } else {
            break;
        }
    }
}

fn next_json_string(content: &str, mut i: usize, end: usize) -> Option<(usize, usize, String)> {
    let bytes = content.as_bytes();
    // Walk until next quote, skipping over non-strings and over full strings.
    while i < end {
        if bytes[i] == b'"' {
            let start = i;
            i += 1;
            let mut out = String::new();
            while i < end {
                match bytes[i] {
                    b'"' => {
                        let finish = i + 1;
                        return Some((start, finish, out));
                    }
                    b'\\' => {
                        i += 1;
                        if i >= end {
                            return None;
                        }
                        // Minimal escape handling: enough to keep scanning stable.
                        let esc = bytes[i];
                        match esc {
                            b'"' => out.push('"'),
                            b'\\' => out.push('\\'),
                            b'/' => out.push('/'),
                            b'b' => out.push('\u{0008}'),
                            b'f' => out.push('\u{000C}'),
                            b'n' => out.push('\n'),
                            b'r' => out.push('\r'),
                            b't' => out.push('\t'),
                            b'u' => {
                                // Skip 4 hex digits; don't decode fully (we just need scanning).
                                // If malformed, bail.
                                if i + 4 >= end {
                                    return None;
                                }
                                i += 4;
                            }
                            _ => {}
                        }
                        i += 1;
                    }
                    b => {
                        out.push(b as char);
                        i += 1;
                    }
                }
            }
            return None;
        }
        i += 1;
    }
    None
}

fn find_matching_brace(content: &str, open_brace_offset: usize) -> Option<usize> {
    let bytes = content.as_bytes();
    if bytes.get(open_brace_offset) != Some(&b'{') {
        return None;
    }

    let mut depth: i64 = 0;
    let mut i = open_brace_offset;
    let mut in_string = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }

        match b {
            b'"' => {
                in_string = true;
            }
            b'{' => {
                depth += 1;
            }
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }

        i += 1;
    }

    None
}

fn find_matching_bracket(content: &str, open_bracket_offset: usize) -> Option<usize> {
    let bytes = content.as_bytes();
    if bytes.get(open_bracket_offset) != Some(&b'[') {
        return None;
    }

    let mut depth: i64 = 0;
    let mut i = open_bracket_offset;
    let mut in_string = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }

        match b {
            b'"' => {
                in_string = true;
            }
            b'[' => {
                depth += 1;
            }
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }

        i += 1;
    }

    None
}

fn position_to_offset_utf16(content: &str, pos: Position) -> Option<usize> {
    let mut line: u32 = 0;
    let mut line_start: usize = 0;

    for (i, ch) in content.char_indices() {
        if line == pos.line {
            // We are on the target line; compute byte offset for UTF-16 character index.
            let line_str = &content[line_start..];
            let line_end = line_str
                .find('\n')
                .map(|d| line_start + d)
                .unwrap_or(content.len());
            return utf16_col_to_offset(&content[line_start..line_end], pos.character)
                .map(|in_line| line_start + in_line);
        }

        if ch == '\n' {
            line += 1;
            line_start = i + ch.len_utf8();
        }
    }

    if line == pos.line {
        let line_end = content.len();
        return utf16_col_to_offset(&content[line_start..line_end], pos.character)
            .map(|in_line| line_start + in_line);
    }

    None
}

fn utf16_col_to_offset(line: &str, col_utf16: u32) -> Option<usize> {
    let mut col: u32 = 0;
    for (byte_idx, ch) in line.char_indices() {
        if col == col_utf16 {
            return Some(byte_idx);
        }
        col += ch.len_utf16() as u32;
        if col > col_utf16 {
            return Some(byte_idx + ch.len_utf8());
        }
    }

    if col == col_utf16 {
        Some(line.len())
    } else {
        None
    }
}

fn offset_to_position_utf16(content: &str, byte_offset: usize) -> Option<Position> {
    if byte_offset > content.len() {
        return None;
    }

    let mut line: u32 = 0;
    let mut line_start: usize = 0;

    for (i, ch) in content.char_indices() {
        if i >= byte_offset {
            let col_utf16 = utf16_len(&content[line_start..byte_offset]);
            return Some(Position {
                line,
                character: col_utf16,
            });
        }

        if ch == '\n' {
            line += 1;
            line_start = i + ch.len_utf8();
        }
    }

    if byte_offset == content.len() {
        let col_utf16 = utf16_len(&content[line_start..byte_offset]);
        return Some(Position {
            line,
            character: col_utf16,
        });
    }

    None
}

fn utf16_len(s: &str) -> u32 {
    s.chars().map(|c| c.len_utf16() as u32).sum()
}

pub async fn serve_stdio() {
    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();

    let (service, socket) = LspService::new(|client| Backend {
        client,
        state: Arc::new(RwLock::new(State::default())),
    });

    Server::new(stdin, stdout, socket).serve(service).await;
}

#[cfg(test)]
mod tests {
    use super::lsp_execute_commands;
    use crate::config::ConfigFs;
    use tempfile::tempdir;

    #[test]
    fn advertised_execute_commands_are_canonical() {
        let cmds = lsp_execute_commands();
        assert!(cmds.contains(&"grimoirecss.explain".to_string()));
        assert!(cmds.contains(&"grimoirecss.refs".to_string()));
        assert!(cmds.contains(&"grimoirecss.stats".to_string()));
        assert!(cmds.contains(&"grimoirecss.explorerIndex".to_string()));
        assert!(!cmds.contains(&"grimoirecss.refsCssVariable".to_string()));
    }

    #[test]
    fn dry_create_scroll_partitions_by_scroll_membership_and_preserves_prefix_semantics() {
        let dir = tempdir().unwrap();
        let cfg_dir = dir.path().join("grimoire").join("config");
        std::fs::create_dir_all(&cfg_dir).unwrap();

        let config_json = r#"{
    "$schema": "https://raw.githubusercontent.com/persevie/grimoire-css/main/src/core/config/config-schema.json",
    "variables": null,
    "scrolls": [
        {
            "name": "box",
            "spells": [
                "height:var(--box-height,_100px)",
                "width:var(--box-width,_100px)"
            ],
            "spellsByArgs": {
                "1": [
                    "padding-top:$1",
                    "padding-right:$1",
                    "padding-bottom:$1",
                    "padding-left:$1"
                ],
                "2": [
                    "padding-top:$1",
                    "padding-bottom:$1",
                    "padding-left:$2",
                    "padding-right:$2"
                ]
            }
        }
    ],
    "projects": [
        {
            "projectName": "test",
            "inputPaths": ["index.html"],
            "output":"./out.css"
        }
    ],
    "shared": null,
    "critical": null,
    "lock": null
}"#;

        let cfg_path = cfg_dir.join("grimoire.config.json");
        std::fs::write(&cfg_path, config_json).unwrap();
        let cfg = ConfigFs::load(dir.path()).unwrap();

        let (extends, spells) =
            super::partition_dry_candidate_tokens_for_new_scroll(&cfg, &["box".to_string()])
                .unwrap();
        assert!(extends.is_empty());
        assert_eq!(spells, vec!["box".to_string()]);

        let (extends, spells) = super::partition_dry_candidate_tokens_for_new_scroll(
            &cfg,
            &["box:10px_20px".to_string()],
        )
        .unwrap();
        assert!(extends.is_empty());
        assert_eq!(spells, vec!["box:10px_20px".to_string()]);

        let (extends, spells) = super::partition_dry_candidate_tokens_for_new_scroll(
            &cfg,
            &["{:hover}box:4px".to_string()],
        )
        .unwrap();
        assert!(extends.is_empty());
        assert_eq!(spells, vec!["{:hover}box:4px".to_string()]);
    }
}
