import type { Plugin } from 'vite';

export interface GrimoireCssOptions {
  /** The directory with `grimoire/config/grimoire.config.json`. Relative to the Vite root. Default: the Vite root. */
  root?: string;
  /**
   * The path of a `grimoire_css` binary, relative to `root`.
   * Default: the binary of the `grimoire-css` package that `root` resolves.
   */
  bin?: string;
}

/** Runs `grimoire_css build` before a build and after each file event of the dev server. */
export default function grimoire(options?: GrimoireCssOptions): Plugin;
