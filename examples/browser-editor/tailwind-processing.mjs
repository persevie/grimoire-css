import init, { transform, browserslistToTargets } from "lightningcss-wasm";
import browserslist from "browserslist";

const aliases = {
  and_chr: "chrome",
  and_ff: "firefox",
  ie_mob: "ie",
  op_mob: "opera",
};
const encoder = new TextEncoder(),
  decoder = new TextDecoder();
let ready;
export function initialize() {
  // Supply a Response promise explicitly: this browser path never probes Node fs.
  return (ready ??= init(
    fetch(new URL("./lightningcss_node.wasm", import.meta.url)),
  ));
}
export function resolveTargets(query) {
  const browsers = browserslist(query.split("\n"));
  const targets = browserslistToTargets(
    browsers.map((entry) => {
      const [name, version] = entry.split(" ");
      return `${aliases[name] || name} ${version}`;
    }),
  );
  return { browsers, targets };
}
export function optimize(css, query) {
  const { targets } = resolveTargets(query);
  return decoder.decode(
    transform({
      filename: "live.css",
      code: encoder.encode(css),
      minify: true,
      targets,
    }).code,
  );
}
