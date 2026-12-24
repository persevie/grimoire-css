import { converter, formatHex, parse } from "./culori.mjs";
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
