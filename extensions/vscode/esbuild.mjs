import esbuild from 'esbuild';

const watch = process.argv.includes('--watch');
// `--test` bundles the unit tests of the parts without the VS Code API for `node --test`.
const tests = process.argv.includes('--test');

/** @type {import('esbuild').BuildOptions} */
const options = {
  entryPoints: tests ? ['src/lsp/release.test.ts'] : ['src/extension.ts'],
  ...(tests ? { outdir: 'dist/test' } : { outfile: 'dist/extension.js' }),
  bundle: true,
  platform: 'node',
  format: 'cjs',
  target: 'node16',
  sourcemap: true,
  sourcesContent: false,
  legalComments: 'none',
  external: ['vscode'],
  logLevel: 'info',
};

if (watch) {
  const ctx = await esbuild.context(options);
  await ctx.watch();
  console.log('[esbuild] watching…');
} else {
  await esbuild.build(options);
}
