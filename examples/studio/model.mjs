// Shared product model and markup. Style vocabularies stay explicit per stack.
export const locations = [
  "Warsaw · Riverside",
  "Copenhagen · Harbour",
  "Lisbon · Jardim",
  "Berlin · Mitte",
  "Paris · Canal",
  "Oslo · Sentrum",
  "Porto · Cedofeita",
  "Vienna · Neubau",
  "Prague · Karlín",
  "Amsterdam · Noord",
];
export const defaults = {
  project: 0,
  brand: "#245c46",
  dark: false,
  layout: "grid",
  gap: 20,
  radius: 16,
  rooms: 3,
};
const brands = [
  "#245c46",
  "#1f4d6b",
  "#a44a22",
  "#614d8c",
  "#8b385d",
  "#315e73",
  "#795323",
  "#3b6253",
  "#475a83",
  "#934f37",
];
export function initialState(project) {
  return {
    ...defaults,
    project,
    brand: brands[project],
    rooms: 3 + (project % 3),
    gap: 20 + project,
    radius: 16 + (project % 5),
  };
}
export function validate(value) {
  const s = { ...defaults, ...value };
  for (const [key, min, max] of [
    ["project", 0, 9],
    ["gap", 8, 40],
    ["radius", 0, 32],
    ["rooms", 1, 6],
  ])
    if (!Number.isInteger(s[key]) || s[key] < min || s[key] > max)
      throw Error(`Invalid ${key}`);
  if (
    !["grid", "list"].includes(s.layout) ||
    typeof s.dark !== "boolean" ||
    typeof s.brand !== "string" ||
    s.brand.length > 80
  )
    throw Error("Invalid theme or layout");
  return s;
}
export const candidates = (html) => [
  ...new Set(
    [...html.matchAll(/class="([^"]*)"/g)]
      .flatMap((m) => m[1].split(/\s+/))
      .filter(Boolean),
  ),
];
export const reset =
  "*,:before,:after{box-sizing:border-box}body,h1,h2,h3,p{margin:0}button,input,select{font:inherit}a{color:inherit}button,a{touch-action:manipulation}button{cursor:pointer}";
export function render(stack, s, theme) {
  const g = stack === "grimoire";
  const choose = (a, b) => (g ? a : b);
  const paper = s.dark ? "#101a17" : "#ffffff";
  const weight = s.dark ? 18 : 6;
  const palette = g
    ? `--accent:${theme.base};--secondary:${theme.complement};--on-accent:${theme.onAccent};--surface:g-mix(${theme.base}_${paper}_${weight});--card:g-mix(${theme.base}_${paper}_2);--edge:g-mix(${theme.base}_${paper}_32);--shadow:g-rgba(${theme.base}_0.12)`
    : Object.entries(theme.roles)
        .map(([k, v]) => `[--${k}:${v}]`)
        .join(" ");
  const root = choose(
    `${palette} font-family:system-ui,_sans-serif line-height:1.5 color:${s.dark ? "#f4f7f5" : "#15251f"} background-color:var(--surface) min-height:100vh padding:32px`,
    `${palette} font-sans leading-[1.5] ${s.dark ? "text-[#f4f7f5]" : "text-[#15251f]"} bg-[var(--surface)] min-h-screen p-8`,
  );
  const shell = choose(
    "max-width:1120px;margin-inline:auto",
    "max-w-[1120px] mx-auto",
  );
  const row = choose(
    "display:flex;align-items:center;justify-content:space-between;gap:16px",
    "flex items-center justify-between gap-4",
  );
  const label = choose(
    "font-size:12px;font-weight:700;letter-spacing:0.12em;text-transform:uppercase",
    "text-xs font-bold tracking-[.12em] uppercase",
  );
  const hero = choose(
    "padding-block:64px;max-width:760px",
    "py-16 max-w-[760px]",
  );
  const title = choose(
    "font-family:Georgia,_serif;font-size:mfs(40px_64px_390px_1280px);font-weight:400;line-height:1.05;letter-spacing:-0.035em",
    "font-[Georgia,serif] text-[clamp(40px,calc(29.483146px+2.696629vw),64px)] font-normal leading-[1.05] tracking-[-.035em]",
  );
  const button = choose(
    "display:inline-block;background-color:var(--accent);color:var(--on-accent);padding:14px_24px;border-radius:999px;text-decoration:none;font-weight:700",
    "inline-block bg-[var(--accent)] text-[var(--on-accent)] px-6 py-[14px] rounded-full no-underline font-bold",
  );
  const intro = `<header data-check="header" class="${row}"><strong class="${label}">Morrow / ${locations[s.project]}</strong><span aria-hidden="true">↗</span></header><section data-check="hero" class="${hero}"><p class="${label}">A better place for your next chapter</p><h1 class="${title}">Room to think.<br>Space to belong.</h1><p class="${choose("margin-block:24px;max-width:520px", "my-6 max-w-[520px]")}">Light-filled workspaces, good coffee and people worth meeting. Find your rhythm at ${locations[s.project].split(" · ")[1]}.</p><a data-check="cta" class="${button}" href="#spaces">Find your space ↗</a></section>`;
  const critical = `<main class="${root}"><div class="${shell}">${intro}</div></main>`;
  const grid = choose(
    `display:grid;gap:${s.gap}px ${s.layout === "grid" ? "(width>=700px)__grid-template-columns:repeat(3,1fr)" : "grid-template-columns:1fr"}`,
    `grid gap-[${s.gap}px] ${s.layout === "grid" ? "min-[700px]:grid-cols-3" : "grid-cols-1"}`,
  );
  const card = choose(
    `padding:24px;border:1px_solid_var(--edge);border-radius:${s.radius}px;background-color:var(--card);box-shadow:0_8px_24px_var(--shadow)`,
    `p-6 border border-solid border-[var(--edge)] rounded-[${s.radius}px] bg-[var(--card)] shadow-[0_8px_24px_var(--shadow)]`,
  );
  const names = [
    "The quiet room",
    "A desk with a view",
    "Your team, together",
    "The workshop",
    "Coffee & conversation",
    "An evening of ideas",
  ];
  const rooms = Array.from(
    { length: s.rooms },
    (_, i) =>
      `<article data-card class="${card}"><div aria-hidden="true" class="${choose(`height:120px;background:linear-gradient(135deg,var(--accent),var(--secondary));border-radius:8px;margin-bottom:24px`, `h-[120px] bg-[linear-gradient(135deg,var(--accent),var(--secondary))] rounded-lg mb-6`)}"></div><p class="${label}">${i % 2 ? "Meet & collaborate" : "Focus & create"}</p><h3 class="${choose("font-size:24px;font-weight:500", "text-2xl font-medium")}">${names[i]}</h3><p>${i % 2 ? "Private room · Up to 8 people" : "Day pass · Flexible hours"}</p><p class="${choose("margin-top:16px;font-weight:700", "mt-4 font-bold")}">From €${25 + s.project + i * 10} / day</p></article>`,
  ).join("");
  const html = `<main class="${root}"><div class="${shell}">${intro}<section id="spaces"><div class="${row} ${choose("margin-bottom:24px", "mb-6")}"><h2>Make room for good work</h2><span>${s.rooms} spaces</span></div><div data-grid class="${grid}">${rooms}</div></section><footer class="${choose("padding-block:48px;font-size:12px", "py-12 text-xs")}">Morrow ${locations[s.project]} · Work well. Live fully.</footer></div></main>`;
  return { html, critical };
}
export function document(title, html, head = "") {
  return `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>${title}</title><meta name="description" content="Morrow coworking spaces — find room for good work."><link rel="icon" href="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg'/%3E">${head}</head><body>${html}</body></html>`;
}
