import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { cpSync, existsSync, readdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

// The plain-script picture decoders `pdf-pages.js` points PDF.js at.
const DECODERS = ['jbig2_nowasm_fallback.js', 'openjpeg_nowasm_fallback.js'];

// What PDF.js reads beside its own script (`src/lib/pdf-pages.js`): the
// fonts and character maps for a PDF that embeds none, and the plain-script
// decoders for a scan's pictures (JBIG2, CCITT fax, JPEG 2000). Copied from
// the pinned package into the build, so they are this app's own files and
// nothing is fetched from elsewhere. The `.wasm` builds of those decoders
// are left behind: the app's policy does not let WebAssembly compile.
const pdfjsData = () => {
  let out = 'dist';
  return {
    name: 'pdfjs-data',
    apply: 'build',
    configResolved(config) {
      // Not the docs site's demo: it keeps no files, so nothing there can
      // open a PDF.
      out = config.mode === 'demo' ? null : config.build.outDir;
    },
    closeBundle() {
      if (!out) return;
      const from = (path) => fileURLToPath(new URL(`./node_modules/pdfjs-dist/${path}`, import.meta.url));
      for (const dir of ['standard_fonts', 'cmaps']) {
        cpSync(from(dir), `${out}/pdfjs/${dir}`, { recursive: true });
      }
      // Only the two decoders and their licences: not the `.wasm` builds,
      // and not the script engine PDF.js keeps there for a document's own
      // script, which this app never runs.
      const wasm = from('wasm');
      cpSync(wasm, `${out}/pdfjs/wasm`, {
        recursive: true,
        filter: (path) => path === wasm || /(?:_nowasm_fallback\.js|LICENSE_[A-Z0-9_]+)$/.test(path),
      });
      // A bump of the pin that renames or drops a decoder must fail here,
      // not ship a viewer that paints a scan blank.
      for (const decoder of DECODERS) {
        if (!existsSync(`${out}/pdfjs/wasm/${decoder}`)) {
          throw new Error(`pdfjs-dist no longer ships wasm/${decoder}: a scanned PDF would paint blank (src/lib/pdf-pages.js)`);
        }
      }
      for (const dir of ['standard_fonts', 'cmaps']) {
        if (readdirSync(`${out}/pdfjs/${dir}`).length === 0) {
          throw new Error(`pdfjs-dist no longer ships ${dir}/ (src/lib/pdf-pages.js)`);
        }
      }
    },
  };
};

// Dev proxies /api to a locally running `mecha serve`; the production build is
// static files that `mecha serve` serves itself.
//
// `--mode demo` builds the same app against `src/demo/` instead of a box, for
// the documentation site to embed. It differs in exactly two ways, both here:
// the fixture transport is switched on, and the base is relative, because the
// docs serve it from `/demo/` while `mecha serve` serves it from `/`.
export default defineConfig(({ mode }) => ({
  plugins: [svelte(), pdfjsData()],
  base: mode === 'demo' ? './' : '/',
  define: {
    'import.meta.env.VITE_MECHA_DEMO': JSON.stringify(mode === 'demo'),
  },
  server: {
    proxy: { '/api': 'http://127.0.0.1:7643' },
  },
  build: {
    outDir: mode === 'demo' ? 'dist-demo' : 'dist',
    emptyOutDir: true,
  },
}));
