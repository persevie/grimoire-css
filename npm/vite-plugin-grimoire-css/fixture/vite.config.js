import grimoire from '../index.js';

// The engine built from this checkout: cargo build --release --bin grimoire_css.
const engine = process.platform === 'win32' ? 'grimoire_css.exe' : 'grimoire_css';

export default {
  plugins: [grimoire({ bin: process.env.GRIMOIRE_CSS_BIN ?? `../../../target/release/${engine}` })],
};
