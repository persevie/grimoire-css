import {
  initialState,
  locations,
  document as pageDocument,
  reset,
} from "./model.mjs";
const form = document.querySelector("#controls"),
  frame = document.querySelector("#preview");
const states = locations.map((_, project) => initialState(project));
let revision = 0,
  pending = null,
  running = false;
const location = form.elements.project;
locations.forEach((name, i) => location.add(new Option(name, i)));
const ready = new Promise((resolve) =>
  frame.addEventListener("load", resolve, { once: true }),
);
frame.srcdoc = pageDocument(
  "Morrow preview",
  "",
  `<style>${reset}</style><style id="live-css"></style>`,
);
function input() {
  return {
    project: +location.value,
    brand: form.elements.brand.value,
    dark: form.elements.dark.checked,
    layout: form.elements.layout.value,
    gap: +form.elements.gap.value,
    radius: +form.elements.radius.value,
    rooms: +form.elements.rooms.value,
  };
}
function showState(s) {
  for (const [k, v] of Object.entries(s)) {
    if (k === "dark") form.elements[k].checked = v;
    else form.elements[k].value = v;
  }
}
async function drain() {
  if (running) return;
  running = true;
  await ready;
  try {
    while (pending) {
      const request = pending;
      pending = null;
      try {
        const started = performance.now();
        const response = await fetch("/api/preview", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(request),
        });
        const result = await response.json();
        if (!response.ok) throw Error(result.error || "Preview failed");
        if (request.revision !== revision) continue;
        const doc = frame.contentDocument;
        doc.getElementById("live-css").textContent = result.css;
        doc.body.innerHTML = result.html;
        states[result.state.project] = result.state;
        const status = document.querySelector("#status");
        status.dataset.error = "false";
        status.textContent = `Up to date · ${(performance.now() - started).toFixed(0)} ms · ${(new TextEncoder().encode(result.css).length / 1024).toFixed(1)} KB CSS`;
        status.dataset.revision = request.revision;
        document.querySelector("#receipt").textContent =
          request.stack === "grimoire"
            ? `Grimoire BuildSession · snapshot ${result.snapshot} · extracted ${result.extracted} document(s), prepared ${result.prepared} project(s). Color module + g-mix / g-rgba.`
            : `Tailwind compile/build · ${result.candidates} candidates · compiler ${result.compilerRecreated ? "renewed after removal" : "reused or first build"}. Culori + application palette.`;
        document.querySelector("#css-preview").textContent = result.css;
        const palette = document.querySelector("#palette");
        palette.replaceChildren();
        for (const color of [
          result.theme.base,
          result.theme.complement,
          result.theme.onAccent,
        ]) {
          const dot = document.createElement("i");
          dot.style.background = color;
          dot.title = color;
          palette.append(dot);
        }
      } catch (error) {
        if (request.revision === revision) {
          const status = document.querySelector("#status");
          status.dataset.error = "true";
          status.textContent = error.message;
        }
      }
    }
  } finally {
    running = false;
  }
}
function schedule() {
  const state = input();
  pending = { stack: form.elements.stack.value, state, revision: ++revision };
  document.querySelector("#gap-value").textContent = `${state.gap} px`;
  document.querySelector("#radius-value").textContent = `${state.radius} px`;
  document.querySelector("#location-name").textContent =
    locations[state.project];
  document.querySelector("#published").href =
    `/.output/${pending.stack}/apps/site-${state.project}/index.html`;
  drain();
}
form.addEventListener("submit", (e) => e.preventDefault());
form.addEventListener("input", (e) => {
  if (e.target === location) showState(states[+location.value]);
  schedule();
});
for (const b of document.querySelectorAll("[data-brand]"))
  b.addEventListener("click", () => {
    form.elements.brand.value = b.dataset.brand;
    schedule();
  });
for (const mode of ["desktop", "mobile"])
  document.getElementById(mode).addEventListener("click", () => {
    frame.classList.toggle("mobile", mode === "mobile");
    for (const x of ["desktop", "mobile"])
      document
        .getElementById(x)
        .setAttribute("aria-pressed", String(x === mode));
  });
schedule();
