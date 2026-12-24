import * as vscode from 'vscode';
import type { DocumentTokenResult } from '../lsp/commands';
import type { LspManager } from '../lsp/lspManager';

// Recognition and ranges belong to the admitted core index. The editor only fences replies.
export async function extractTokenAtPosition(
  lsp: LspManager,
  document: vscode.TextDocument,
  position: vscode.Position,
  cancellation?: vscode.CancellationToken
): Promise<DocumentTokenResult | undefined> {
  const version = document.version;
  const folder = vscode.workspace.getWorkspaceFolder(document.uri);
  if (!folder || document.isClosed || cancellation?.isCancellationRequested) return;
  try {
    await lsp.ensureStarted(folder);
    const result = await lsp.documentToken(
      folder,
      {
        uri: document.uri.toString(),
        position: { line: position.line, character: position.character },
        version,
      },
      cancellation
    );
    if (document.isClosed || document.version !== version || cancellation?.isCancellationRequested)
      return;
    return result ?? undefined;
  } catch (error) {
    if (
      error instanceof vscode.CancellationError ||
      (typeof error === 'object' && error !== null && 'code' in error && error.code === -32800)
    )
      return;
    if (document.isClosed || document.version !== version || cancellation?.isCancellationRequested)
      return;
    throw error;
  }
}
