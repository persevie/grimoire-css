import { constants as fsConstants } from 'node:fs';
import * as fs from 'node:fs/promises';
import { access } from 'node:fs/promises';
import * as path from 'node:path';
import * as vscode from 'vscode';
import {
  LanguageClient,
  type LanguageClientOptions,
  RevealOutputChannelOn,
  type ServerOptions,
} from 'vscode-languageclient/node';
import type { Logger } from '../utils/log';
import {
  type ConfigSummary,
  type DocumentSpellsArgs,
  type DocumentSpellsResult,
  type DocumentTokenArgs,
  type DocumentTokenResult,
  type DryCandidatesResult,
  type DryCreateScrollArgs,
  type EntityDetailsArgs,
  type EntityDetailsResult,
  type ExplainClassTokenResult,
  type ExplorerIndexResult,
  executeCommand,
  type LintResult,
  type ListScrollsResult,
  type LspWorkspaceEdit,
  type RefsResult,
  type StatsArgs,
} from './commands';
import { isCompatibleEngineVersion, type Release, selectLspAsset, verifyDigest } from './release';

type FolderState = {
  folder: vscode.WorkspaceFolder;
  client: LanguageClient;
  epoch: number;
  status: {
    checkRunning: boolean;
    lintRunning: boolean;
    dryRunning: boolean;
  };
  cache: {
    configSummary?: ConfigSummary;
    listScrolls?: ListScrollsResult;
    listVars?: Array<{ name: string; value: string }>;
    explorerIndex?: ExplorerIndexResult;
    lint?: LintResult;
    dry?: DryCandidatesResult;
    lastRefs?: RefsResult;
  };
};

export class LspManager implements vscode.Disposable {
  private readonly states = new Map<string, FolderState>();
  private readonly starting = new Map<string, Promise<void>>();
  private downloading?: Promise<string | undefined>;
  private disposed = false;

  constructor(
    private readonly context: vscode.ExtensionContext,
    private readonly logger: Logger
  ) {
    const changed = (document: vscode.TextDocument) => {
      const folder = vscode.workspace.getWorkspaceFolder(document.uri);
      const state = folder ? this.states.get(folder.uri.toString()) : undefined;
      if (state) {
        state.epoch += 1;
        state.cache = {};
      }
    };
    context.subscriptions.push(
      vscode.workspace.onDidOpenTextDocument(changed),
      vscode.workspace.onDidChangeTextDocument((event) => changed(event.document)),
      vscode.workspace.onDidCloseTextDocument(changed)
    );
  }

  dispose(): void {
    this.disposed = true;
    for (const state of this.states.values()) {
      void state.client.stop();
      state.client.dispose();
    }
    this.states.clear();
  }

  getFolders(): vscode.WorkspaceFolder[] {
    return Array.from(this.states.values()).map((s) => s.folder);
  }

  getActiveOrFirstFolder(): vscode.WorkspaceFolder | undefined {
    const editor = vscode.window.activeTextEditor;
    if (editor) {
      const folder = vscode.workspace.getWorkspaceFolder(editor.document.uri);
      if (folder && this.states.has(folder.uri.toString())) return folder;
    }
    return this.getFolders()[0];
  }

  async ensureStarted(folder: vscode.WorkspaceFolder): Promise<void> {
    const key = folder.uri.toString();
    if (this.disposed) throw new vscode.CancellationError();
    if (this.states.has(key)) return;
    const pending = this.starting.get(key);
    if (pending) return pending;
    const startup = this.startFolder(folder).finally(() => this.starting.delete(key));
    this.starting.set(key, startup);
    return startup;
  }

  private async startFolder(folder: vscode.WorkspaceFolder): Promise<void> {
    const key = folder.uri.toString();
    const cfg = vscode.workspace.getConfiguration('grimoireCss');
    const explicit = cfg.get<string | null>('lsp.path', null);
    let client: LanguageClient | undefined;
    if (explicit) {
      if (!(await isExecutable(explicit))) {
        throw new Error(`grimoireCss.lsp.path is set but not executable: ${explicit}`);
      }
      client = await this.startClient(folder, explicit);
    } else {
      let firstFailure: unknown;
      for await (const serverPath of this.resolveServerPaths(folder)) {
        try {
          client = await this.startClient(folder, serverPath);
          break;
        } catch (error) {
          if (this.disposed || error instanceof vscode.CancellationError) throw error;
          firstFailure ??= error;
          this.logger.info(`Skipping ${serverPath}: ${String(error)}`);
        }
      }
      if (!client) {
        throw (
          firstFailure ??
          new Error(
            'No compatible grimoire_css_lsp found. Build it with `cargo build --features lsp --bin grimoire_css_lsp` or set grimoireCss.lsp.path.'
          )
        );
      }
    }

    this.states.set(key, {
      folder,
      client,
      epoch: 0,
      status: { checkRunning: false, lintRunning: false, dryRunning: false },
      cache: {},
    });
  }

  private async startClient(
    folder: vscode.WorkspaceFolder,
    serverPath: string
  ): Promise<LanguageClient> {
    if (this.disposed) throw new vscode.CancellationError();
    const serverOptions: ServerOptions = {
      command: serverPath,
      args: [],
      options: { cwd: folder.uri.fsPath },
    };

    const outputChannel = vscode.window.createOutputChannel(
      `Grimoire CSS Server (${folder.name})`,
      {
        log: true,
      }
    );
    const clientOptions: LanguageClientOptions = {
      workspaceFolder: folder,
      documentSelector: [{ scheme: 'file' }],
      outputChannel,
      revealOutputChannelOn: RevealOutputChannelOn.Never,
    };

    const client = new LanguageClient('grimoirecss', 'GrimoireCSS', serverOptions, clientOptions);

    this.logger.info(`Starting LSP for ${folder.name} using ${serverPath}`);
    try {
      await withTimeout(
        client.start(),
        30_000,
        `Timed out starting grimoire_css_lsp for ${folder.name}. Check network/LSP logs or set grimoireCss.lsp.path.`
      );
      const initialized = client.initializeResult;
      const version = initialized?.serverInfo?.version;
      const parserApi = initialized?.capabilities.experimental?.grimoireCss?.parserApiVersion;
      if (!isCompatibleEngineVersion(version) || parserApi !== 2) {
        throw new Error(
          `Incompatible Grimoire CSS LSP (${version ?? 'unknown version'}, parser API ${parserApi ?? 'missing'}). ` +
            'Toolkit 2 requires engine 2.x with parser API 2. Build/install Grimoire CSS 2 and set grimoireCss.lsp.path to its grimoire_css_lsp executable.'
        );
      }
      if (this.disposed) throw new vscode.CancellationError();
    } catch (error) {
      try {
        await client.dispose();
      } catch (stopError) {
        this.logger.info(`Failed to stop rejected LSP for ${folder.name}: ${String(stopError)}`);
      } finally {
        outputChannel.dispose();
      }
      throw error;
    }

    this.context.subscriptions.push(client, outputChannel);
    return client;
  }

  async restartAll(): Promise<void> {
    await Promise.allSettled(this.starting.values());
    const folders = this.getFolders();

    // Stop+dispose existing clients first.
    for (const state of this.states.values()) {
      try {
        await state.client.stop();
      } catch {
        // ignore
      }
      try {
        state.client.dispose();
      } catch {
        // ignore
      }
    }
    this.states.clear();

    // Re-resolve server path and recreate clients.
    for (const folder of folders) {
      await this.ensureStarted(folder);
    }
  }

  async refreshAll(): Promise<void> {
    for (const state of this.states.values()) {
      await this.refreshFolder(state.folder);
    }
  }

  async checkAll(): Promise<void> {
    for (const state of this.states.values()) {
      await this.checkFolder(state.folder);
    }
  }

  async refreshFolder(folder: vscode.WorkspaceFolder): Promise<void> {
    const state = this.mustGetState(folder);
    state.cache.configSummary = await this.configSummary(folder);
    state.cache.listScrolls = await this.listScrolls(folder);
    state.cache.listVars = await this.listVars(folder);
    state.cache.explorerIndex = await this.explorerIndex(folder);
  }

  async checkFolder(folder: vscode.WorkspaceFolder): Promise<void> {
    const state = this.mustGetState(folder);
    state.status.checkRunning = true;
    try {
      state.cache.lint = await this.lint(folder);
      state.cache.dry = await this.dryCandidates(folder);
    } finally {
      state.status.checkRunning = false;
    }
  }

  async runDry(folder: vscode.WorkspaceFolder): Promise<DryCandidatesResult> {
    const state = this.mustGetState(folder);
    state.status.dryRunning = true;
    try {
      state.cache.dry = await this.dryCandidates(folder);
      return state.cache.dry;
    } finally {
      state.status.dryRunning = false;
    }
  }

  async runLint(folder: vscode.WorkspaceFolder): Promise<LintResult> {
    const state = this.mustGetState(folder);
    state.status.lintRunning = true;
    try {
      state.cache.lint = await this.lint(folder);
      return state.cache.lint;
    } finally {
      state.status.lintRunning = false;
    }
  }

  getStatus(folder: vscode.WorkspaceFolder): FolderState['status'] {
    return this.mustGetState(folder).status;
  }

  getCache(folder: vscode.WorkspaceFolder): FolderState['cache'] {
    return this.mustGetState(folder).cache;
  }

  async getConfigSummary(folder: vscode.WorkspaceFolder): Promise<ConfigSummary> {
    const state = this.mustGetState(folder);
    if (!state.cache.configSummary) state.cache.configSummary = await this.configSummary(folder);
    return state.cache.configSummary;
  }

  async explain(folder: vscode.WorkspaceFolder, token: string): Promise<ExplainClassTokenResult> {
    return this.execute<ExplainClassTokenResult>(folder, 'grimoirecss.explain', [token, true]);
  }

  async refs(folder: vscode.WorkspaceFolder, query: string): Promise<RefsResult> {
    return this.execute<RefsResult>(folder, 'grimoirecss.refs', [query, true]);
  }

  setLastRefs(folder: vscode.WorkspaceFolder, refs: RefsResult): void {
    const state = this.mustGetState(folder);
    state.cache.lastRefs = refs;
  }

  async stats(folder: vscode.WorkspaceFolder, args: StatsArgs): Promise<unknown> {
    return this.execute<unknown>(folder, 'grimoirecss.stats', [args]);
  }

  async entityDetails(
    folder: vscode.WorkspaceFolder,
    args: EntityDetailsArgs
  ): Promise<EntityDetailsResult> {
    return this.execute<EntityDetailsResult>(folder, 'grimoirecss.entityDetails', [args]);
  }

  async getExplorerIndex(folder: vscode.WorkspaceFolder): Promise<ExplorerIndexResult> {
    const state = this.mustGetState(folder);
    if (!state.cache.explorerIndex) state.cache.explorerIndex = await this.explorerIndex(folder);
    return state.cache.explorerIndex;
  }

  async documentToken(
    folder: vscode.WorkspaceFolder,
    args: DocumentTokenArgs,
    cancellation?: vscode.CancellationToken
  ): Promise<DocumentTokenResult | null> {
    return this.execute<DocumentTokenResult | null>(
      folder,
      'grimoirecss.tokenAt',
      [args],
      cancellation
    );
  }

  async documentSpells(
    folder: vscode.WorkspaceFolder,
    args: DocumentSpellsArgs
  ): Promise<DocumentSpellsResult> {
    return this.execute<DocumentSpellsResult>(folder, 'grimoirecss.documentSpells', [args]);
  }

  async dryCreateScroll(
    folder: vscode.WorkspaceFolder,
    args: DryCreateScrollArgs
  ): Promise<LspWorkspaceEdit> {
    // Returned edit is generated by the LSP (authoritative ranges).
    return this.execute<LspWorkspaceEdit>(folder, 'grimoirecss.dryCreateScroll', [args]);
  }

  private async listScrolls(folder: vscode.WorkspaceFolder): Promise<ListScrollsResult> {
    return this.execute<ListScrollsResult>(folder, 'grimoirecss.listScrolls', [true]);
  }

  private async listVars(
    folder: vscode.WorkspaceFolder
  ): Promise<Array<{ name: string; value: string }>> {
    return this.execute<Array<{ name: string; value: string }>>(folder, 'grimoirecss.listVars', [
      true,
    ]);
  }

  private async configSummary(folder: vscode.WorkspaceFolder): Promise<ConfigSummary> {
    return this.execute<ConfigSummary>(folder, 'grimoirecss.configSummary', [true]);
  }

  private async explorerIndex(folder: vscode.WorkspaceFolder): Promise<ExplorerIndexResult> {
    return this.execute<ExplorerIndexResult>(folder, 'grimoirecss.explorerIndex', []);
  }

  private async lint(folder: vscode.WorkspaceFolder): Promise<LintResult> {
    return this.execute<LintResult>(folder, 'grimoirecss.lint', [true]);
  }

  private async dryCandidates(folder: vscode.WorkspaceFolder): Promise<DryCandidatesResult> {
    return this.execute<DryCandidatesResult>(folder, 'grimoirecss.dryCandidates', [
      undefined,
      undefined,
      true,
    ]);
  }

  private async execute<T>(
    folder: vscode.WorkspaceFolder,
    command: string,
    args: unknown[],
    cancellation?: vscode.CancellationToken
  ): Promise<T> {
    const state = this.mustGetState(folder);

    const timeoutMs =
      vscode.workspace
        .getConfiguration('grimoireCss')
        .get<number>('timeouts.executeCommandMs', 15000) ?? 15000;

    const epoch = state.epoch;
    const result = await executeCommand<T>(state.client, command, args, timeoutMs, cancellation);
    if (
      state.epoch !== epoch ||
      this.states.get(folder.uri.toString()) !== state ||
      cancellation?.isCancellationRequested
    )
      throw new vscode.CancellationError();
    return result;
  }

  private mustGetState(folder: vscode.WorkspaceFolder): FolderState {
    const key = folder.uri.toString();
    const state = this.states.get(key);
    if (!state) {
      throw new Error(`No LSP client for folder: ${folder.name}`);
    }
    return state;
  }

  private async *resolveServerPaths(folder: vscode.WorkspaceFolder): AsyncGenerator<string> {
    const cfg = vscode.workspace.getConfiguration('grimoireCss');
    const prefer = cfg.get<string>('lsp.prefer', 'auto');
    const autoDownload = prefer !== 'local' && cfg.get<boolean>('lsp.autoDownload', true);
    if (prefer === 'downloaded') {
      yield* this.downloadedServerPaths(autoDownload);
      yield* this.localServerPaths(folder);
    } else {
      yield* this.localServerPaths(folder);
      yield* this.downloadedServerPaths(autoDownload);
    }
  }

  private async *localServerPaths(folder: vscode.WorkspaceFolder): AsyncGenerator<string> {
    const candidates: string[] = [];
    const exe = process.platform === 'win32' ? 'grimoire_css_lsp.exe' : 'grimoire_css_lsp';

    // In extension development, `cargo build` produces debug binaries by default.
    // Prefer debug so the user doesn't have to build `--release` to get new LSP commands.
    const preferDebug = this.context.extensionMode === vscode.ExtensionMode.Development;
    if (preferDebug) {
      candidates.push(path.join(folder.uri.fsPath, 'target', 'debug', exe));
      candidates.push(path.join(folder.uri.fsPath, 'target', 'release', exe));
    } else {
      candidates.push(path.join(folder.uri.fsPath, 'target', 'release', exe));
      candidates.push(path.join(folder.uri.fsPath, 'target', 'debug', exe));
    }

    // Dev ergonomics: when running the extension from this repo, the LSP is usually built at
    // <repoRoot>/target/(debug|release)/grimoire_css_lsp while the workspace might be a nested folder.
    // Check relative to extension development path.
    //
    // Note: this repo places the extension at <repoRoot>/extensions/vscode, so repoRoot is two levels up.
    const repoRootFromExtension = path.resolve(this.context.extensionPath, '..', '..');
    if (preferDebug) {
      candidates.push(path.join(repoRootFromExtension, 'target', 'debug', exe));
      candidates.push(path.join(repoRootFromExtension, 'target', 'release', exe));
    } else {
      candidates.push(path.join(repoRootFromExtension, 'target', 'release', exe));
      candidates.push(path.join(repoRootFromExtension, 'target', 'debug', exe));
    }

    // Also try walking up from workspace folder to find a parent target/ (useful when user opens
    // a nested folder inside a mono-repo).
    for (const p of await findUpTargetCandidates(folder.uri.fsPath, exe, 8)) {
      candidates.push(p);
    }

    for (const directory of (process.env.PATH ?? '').split(path.delimiter)) {
      if (directory) candidates.push(path.resolve(directory, exe));
    }

    for (const p of new Set(candidates)) {
      if (await isExecutable(p)) yield p;
    }
  }

  private async *downloadedServerPaths(autoDownload: boolean): AsyncGenerator<string> {
    const downloadedPath = this.context.globalState.get<string>('grimoireCss.lsp.downloadedPath');
    const downloadedVersion = this.context.globalState.get<string>(
      'grimoireCss.lsp.downloadedVersion'
    );
    if (
      downloadedPath &&
      isCompatibleEngineVersion(downloadedVersion) &&
      (await isExecutable(downloadedPath))
    ) {
      yield downloadedPath;
    }

    if (!autoDownload) return;

    this.downloading ??= this.tryDownloadLatest().finally(() => {
      this.downloading = undefined;
    });
    const downloaded = await this.downloading.catch((error: unknown) => {
      this.logger.info(`Failed to download Grimoire CSS LSP: ${String(error)}`);
      return undefined;
    });
    if (downloaded) yield downloaded;
  }

  private async tryDownloadLatest(): Promise<string | undefined> {
    const release = await fetchLatestRelease();
    if (!release) return undefined;
    const asset = selectLspAsset(release, process.platform, process.arch);
    if (!asset) return undefined;

    const bytes = await download(asset.browser_download_url);
    verifyDigest(asset, bytes);

    const storageDir = this.context.globalStorageUri;
    await vscode.workspace.fs.createDirectory(storageDir);
    const server = vscode.Uri.joinPath(
      storageDir,
      process.platform === 'win32' ? 'grimoire_css_lsp.exe' : 'grimoire_css_lsp'
    );
    await vscode.workspace.fs.writeFile(server, bytes);
    if (process.platform !== 'win32') await fs.chmod(server.fsPath, 0o755);

    await this.context.globalState.update('grimoireCss.lsp.downloadedPath', server.fsPath);
    await this.context.globalState.update('grimoireCss.lsp.downloadedVersion', release.tag_name);
    return server.fsPath;
  }
}

async function withTimeout<T>(p: Promise<T>, timeoutMs: number, message: string): Promise<T> {
  let timeoutId: NodeJS.Timeout | undefined;
  const timeoutPromise = new Promise<never>((_, reject) => {
    timeoutId = setTimeout(() => reject(new Error(message)), timeoutMs);
  });

  try {
    return await Promise.race([p, timeoutPromise]);
  } finally {
    if (timeoutId) clearTimeout(timeoutId);
  }
}

async function isExecutable(p: string): Promise<boolean> {
  try {
    await access(p, fsConstants.X_OK);
    return (await fs.stat(p)).isFile();
  } catch {
    return false;
  }
}

async function findUpTargetCandidates(
  startDir: string,
  exeName: string,
  maxDepth: number
): Promise<string[]> {
  const results: string[] = [];
  let current = startDir;

  for (let depth = 0; depth <= maxDepth; depth++) {
    results.push(path.join(current, 'target', 'release', exeName));
    results.push(path.join(current, 'target', 'debug', exeName));

    const parent = path.dirname(current);
    if (parent === current) break;
    current = parent;
  }

  // Deduplicate while preserving order.
  return Array.from(new Set(results));
}

async function fetchLatestRelease(): Promise<Release | undefined> {
  try {
    const url = 'https://api.github.com/repos/persevie/grimoire-css/releases/latest';
    const res = await fetchWithTimeout(
      url,
      {
        headers: {
          'User-Agent': 'grimoirecss-vscode',
        },
      },
      15_000
    );
    if (!res.ok) return undefined;
    const json = (await res.json()) as Release;
    if (!json?.tag_name) return undefined;
    return json;
  } catch {
    return undefined;
  }
}

async function download(url: string): Promise<Uint8Array> {
  const res = await fetchWithTimeout(
    url,
    {
      headers: {
        'User-Agent': 'grimoirecss-vscode',
      },
    },
    60_000
  );
  if (!res.ok) throw new Error(`Download failed: ${res.status} ${res.statusText}`);

  return new Uint8Array(await res.arrayBuffer());
}

async function fetchWithTimeout(
  url: string,
  init: RequestInit,
  timeoutMs: number
): Promise<Response> {
  const controller = new AbortController();
  const id = setTimeout(() => controller.abort(), timeoutMs);
  try {
    return await fetch(url, {
      ...init,
      signal: controller.signal,
    });
  } finally {
    clearTimeout(id);
  }
}
