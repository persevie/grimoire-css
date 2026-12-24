import { fileURLToPath } from "node:url";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { performance } from "node:perf_hooks";
import { compile } from "tailwindcss";
import { converter, formatHex, parse } from "culori";
import { candidates, render, validate } from "./model.mjs";

// Fixed utility theme: no component CSS, preflight or filesystem scanner here.
export const tailwindInput =
  "@theme { --spacing: .25rem; --font-sans: system-ui, sans-serif; --text-xs: .75rem; --text-2xl: 1.5rem; --font-weight-normal: 400; --font-weight-medium: 500; --font-weight-bold: 700; --radius-lg: .5rem; } @tailwind utilities;";
export class Grimoire {
  constructor() {
    this.pending = [];
    this.child = spawn(
      fileURLToPath(
        new URL("./engine/target/release/studio-engine", import.meta.url),
      ),
      [],
      { stdio: ["pipe", "pipe", "inherit"] },
    );
    createInterface({ input: this.child.stdout }).on("line", (line) => {
      const next = this.pending.shift();
      if (!next) return;
      try {
        const r = JSON.parse(line);
        r.ok ? next.resolve(r.value) : next.reject(Error(r.error));
      } catch (e) {
        next.reject(e);
      }
    });
    this.child.on("error", (e) => this.fail(e));
    this.child.on("exit", (code) => {
      this.closed = true;
      this.fail(Error(`Grimoire worker exited (${code})`));
    });
  }
  fail(e) {
    for (const p of this.pending.splice(0)) p.reject(e);
  }
  request(value) {
    if (this.closed) return Promise.reject(Error("Worker closed"));
    return new Promise((resolve, reject) => {
      this.pending.push({ resolve, reject });
      this.child.stdin.write(JSON.stringify(value) + "\n");
    });
  }
  snapshot() {
    return this.request({ op: "snapshot" });
  }
  theme(color) {
    return this.request({ op: "theme", color });
  }
  compile(project, html) {
    return this.request({ op: "compile", project, html });
  }
  close() {
    this.child.stdin.end();
  }
}
const rgb = converter("rgb"),
  hsl = converter("hsl");
export function tailwindTheme(input, dark) {
  const parsed = parse(input);
  if (!parsed || (parsed.alpha ?? 1) !== 1)
    throw Error("Invalid opaque CSS brand color");
  const base = formatHex(rgb(parsed));
  const c = rgb(base);
  const h = hsl(c);
  const complement = formatHex({
    mode: "hsl",
    h: (h.h ?? 0) + 180,
    s: h.s,
    l: h.l,
  });
  const channels = [c.r, c.g, c.b];
  const l = channels.reduce(
    (sum, x, i) =>
      sum +
      (x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4) *
        [0.2126, 0.7152, 0.0722][i],
    0,
  );
  const white = 1.05 / (l + 0.05),
    black = (l + 0.05) / 0.05,
    onAccent = white >= black ? "#ffffff" : "#000000";
  const paper = rgb(dark ? "#101a17" : "#ffffff");
  const mix = (weight) =>
    formatHex({
      mode: "rgb",
      r: c.r * weight + paper.r * (1 - weight),
      g: c.g * weight + paper.g * (1 - weight),
      b: c.b * weight + paper.b * (1 - weight),
    });
  return {
    base,
    complement,
    onAccent,
    contrast: Math.max(white, black),
    roles: {
      accent: base,
      secondary: complement,
      "on-accent": onAccent,
      surface: mix(dark ? 0.18 : 0.06),
      card: mix(0.02),
      edge: mix(0.32),
      shadow: `rgba(${channels.map((x) => Math.round(x * 255)).join(",")},0.12)`,
    },
  };
}
export class Tailwind {
  constructor() {
    this.projects = new Map();
  }
  snapshot() {
    return Object.fromEntries([...this.projects].map(([id, s]) => [id, s.css]));
  }
  async compile(project, html, exclude = new Set()) {
    const started = performance.now(),
      next = new Set(
        candidates(html).filter((candidate) => !exclude.has(candidate)),
      );
    let state = this.projects.get(project);
    const reset = !!state && [...state.candidates].some((c) => !next.has(c));
    if (!state || reset)
      state = { compiler: await compile(tailwindInput), candidates: next };
    state.candidates = next;
    this.projects.set(project, state);
    const css = state.compiler.build([...next]);
    state.css = css;
    return {
      css,
      engineMs: performance.now() - started,
      compilerRecreated: reset,
      candidates: next.size,
    };
  }
}
export async function update(stack, input, g, t) {
  const state = validate(input);
  if (!["grimoire", "tailwind"].includes(stack)) throw Error("Invalid stack");
  const theme =
    stack === "grimoire"
      ? await g.theme(state.brand)
      : tailwindTheme(state.brand, state.dark);
  const markup = render(stack, state, theme);
  const result = await (stack === "grimoire" ? g : t).compile(
    state.project,
    markup.html,
  );
  return { ...result, ...markup, theme, state };
}
