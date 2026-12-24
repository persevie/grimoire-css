import * as vscode from 'vscode';
import type { LspManager } from '../lsp/lspManager';
import { extractTokenAtPosition } from './tokenExtract';
export type CommandIds = { explainToken: string; findRefs: string; stats: string };
export function registerHover(lsp: LspManager, commands?: CommandIds): vscode.Disposable {
  const cmd = commands ?? { explainToken: 'grimoirecss.explainToken' };
  return vscode.languages.registerHoverProvider(
    { scheme: 'file' },
    {
      async provideHover(document, position, cancellation) {
        const result = await extractTokenAtPosition(lsp, document, position, cancellation);
        if (!result) return;
        const md = new vscode.MarkdownString(undefined, true);
        md.isTrusted = true;
        md.appendMarkdown(
          `[Explain](command:${cmd.explainToken}?${encodeURIComponent(JSON.stringify([result.token]))})  `
        );
        return new vscode.Hover(
          md,
          new vscode.Range(
            result.range.start.line,
            result.range.start.character,
            result.range.end.line,
            result.range.end.character
          )
        );
      },
    }
  );
}
