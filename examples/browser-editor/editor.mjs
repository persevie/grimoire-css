import {
  initialState,
  locations,
  document as pageDocument,
  reset,
} from "./model.mjs";
const form = document.querySelector("#controls"),
  frame = document.querySelector("#preview");
const worker = new Worker("./worker.mjs", { type: "module" });
const waiting = new Map();
worker.onmessage = ({ data }) => {
  const task = waiting.get(data.revision);
  if (!task) return;
  waiting.delete(data.revision);
  data.ok ? task.resolve(data.result) : task.reject(Error(data.error));
};
worker.onerror = (error) => {
  for (const task of waiting.values()) task.reject(Error(error.message));
  waiting.clear();
};
function compileInWorker(request) {
  return new Promise((resolve, reject) => {
    waiting.set(request.revision, { resolve, reject });
    worker.postMessage(request);
  });
}
const selected = new URL(window.location.href).searchParams.get("engine");
if (["grimoire", "tailwind"].includes(selected))
  form.elements.stack.value = selected;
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
        const result = await compileInWorker(request);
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
          `${request.stack === "grimoire" ? "Grimoire WASM · build_in_memory + Color" : "Tailwind + Culori + Lightning CSS WASM + Browserslist"} · Web Worker · ${result.engineMs.toFixed(2)} ms compilation · no compilation server`;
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
  pending = {
    stack: form.elements.stack.value,
    state,
    targets: form.elements.targets.value,
    revision: ++revision,
  };
  document.querySelector("#gap-value").textContent = `${state.gap} px`;
  document.querySelector("#radius-value").textContent = `${state.radius} px`;
  document.querySelector("#location-name").textContent =
    locations[state.project];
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
