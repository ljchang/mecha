// Run from web with node src/demo/standalone.mjs to open Mail via file://.
import { build } from 'vite';
import { mkdirSync, writeFileSync } from 'node:fs';

const outDir = 'dist-demo';
const { output } = await build({
  mode: 'demo',
  build: {
    outDir, write: false, cssCodeSplit: false, assetsInlineLimit: 1000000,
    rollupOptions: { output: { inlineDynamicImports: true } },
  },
});
const js = output.find(a => a.type === 'chunk').code.replace(/<\/script/gi, '<\\/script');
const css = output.find(a => a.fileName.endsWith('.css')).source;
mkdirSync(outDir, { recursive: true });
writeFileSync(outDir + '/mail.html', `<!doctype html>
<meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Mail · mecha demo</title><style>${css}</style>
<div id="app"></div><script>if (!location.hash) location.hash = "mail";</script>
<script type="module">${js}</script>`);
