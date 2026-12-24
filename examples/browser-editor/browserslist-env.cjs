// Data-backed browser implementation of the two hooks omitted by Browserslist's
// official browser environment. Follow its Node provider's normalization contract.
const base = require("browserslist/browser.js");
const region = require("caniuse-lite/dist/unpacker/region").default;
const feature = require("caniuse-lite/dist/unpacker/feature").default;
const BrowserslistError = require("browserslist/error.js");
const regions = require("bundled:caniuse-regions");
const features = require("bundled:caniuse-features");

module.exports = {
  ...base,
  loadCountry(usage, country, browsers) {
    if (usage[country]) return;
    const code = country.replace(/[^\w-]/g, "");
    if (!Object.hasOwn(regions, code))
      throw new BrowserslistError(`Unknown region name \`${code}\`.`);
    const unpacked = region(regions[code]);
    const flattened = Object.create(null);
    for (const [browser, versions] of Object.entries(unpacked)) {
      for (const [version, amount] of Object.entries(versions)) {
        const normalized =
          version === "0" ? browsers[browser].versions.at(-1) : version;
        flattened[`${browser} ${normalized}`] = amount;
      }
    }
    usage[country] = flattened;
  },
  loadFeature(cache, input) {
    const name = input.replace(/[^\w-]/g, "");
    if (cache[name]) return;
    if (!Object.hasOwn(features, name))
      throw new BrowserslistError(`Unknown feature name \`${name}\`.`);
    cache[name] = feature(features[name]).stats;
  },
};
