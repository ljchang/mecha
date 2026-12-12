import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { cpSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

// The fonts and character maps PDF.js reads for a PDF that embeds none
// (`src/lib/pdf-pages.js`). Copied from the pinned package into the build,
// so they are this app's own files and nothing is fetched from elsewhere.
const pdfjsData = () => {
  let out = 'dist';
  return {
    name: 'pdfjs-data',
    apply: 'build',
    configResolved(config) {
      out = config.build.outDir;
    },
    closeBundle() {
      for (const dir of ['standard_fonts', 'cmaps']) {
        cpSync(
          fileURLToPath(new URL(`./node_modules/pdfjs-dist/${dir}`, import.meta.url)),
          `${out}/pdfjs/${dir}`,
          { recursive: true },
        );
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
