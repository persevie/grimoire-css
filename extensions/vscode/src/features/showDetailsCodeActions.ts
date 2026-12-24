import * as vscode from 'vscode';
import type { LspManager } from '../lsp/lspManager';
import { extractTokenAtPosition } from './tokenExtract';

type CommandIds = {
  showDetails: string;
};

export function registerShowDetailsCodeActions(
  lsp: LspManager,
  commands: CommandIds
): vscode.Disposable {
  return vscode.languages.registerCodeActionsProvider(
    { scheme: 'file' },
    {
      async provideCodeActions(document, range, _context, cancellation) {
        const result = await extractTokenAtPosition(lsp, document, range.start, cancellation);
        const token = result?.token;
        if (!token) return;

        const entityToken = pickEntityToken(token);
        if (!entityToken) return;

        const action = new vscode.CodeAction(
          'GrimoireCSS: Show details',
          vscode.CodeActionKind.Refactor
        );
        action.command = {
          command: commands.showDetails,
          title: 'Show details',
          arguments: [entityToken],
        };
        return [action];
      },
    },
    { providedCodeActionKinds: [vscode.CodeActionKind.Refactor] }
  );
}

function pickEntityToken(token: string): string | undefined {
  const t = token.trim();
  if (t.length === 0) return undefined;

  // Prefer $var inside a larger token.
  const m = t.match(/\$[a-zA-Z0-9_-]+/);
  if (m) return m[0];

  // Scroll names are plain tokens; allow leading '.' as in CSS selectors.
  if (/^[A-Za-z0-9_.-]+$/.test(t)) return t;

  return undefined;
}
