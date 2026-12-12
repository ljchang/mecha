// PDF.js, loaded when the first PDF is opened and not before.
//
// The file is parsed in a worker and painted to canvases. Nothing of it is
// given to the browser's own PDF reader, and nothing in it runs: no script
// (PDF.js runs a document's script only in a sandbox this app never loads),
// no XFA form, and no fetch of its own. The pinned build has no path that
// compiles code from a document, and the app's policy would refuse one. Its
// links are paint, not links.
//
// What PDF.js loads beside itself is this app's own files, copied into the
// build (`vite.config.js`): fonts and character maps for a file that embeds
// none, and the plain-script decoders a scan's pictures need. `useWasm` is
// off because the policy lets no WebAssembly compile, and `wasmUrl` is
// still given: it is where the worker finds those plain-script decoders,
// and without it a scanned page paints blank.

import workerUrl from 'pdfjs-dist/build/pdf.worker.min.mjs?url';

let loaded = null;

async function pdfjs() {
  if (!loaded) {
    loaded = import('pdfjs-dist').then((lib) => {
      lib.GlobalWorkerOptions.workerSrc = workerUrl;
      return lib;
    });
  }
  return loaded;
}

/** Open a PDF from its bytes. The task has `.promise` and `.destroy()`. */
export async function openPdf(bytes) {
  const lib = await pdfjs();
  const base = import.meta.env.BASE_URL;
  return lib.getDocument({
    data: bytes,
    enableXfa: false,
    useWasm: false,
    wasmUrl: `${base}pdfjs/wasm/`,
    useWorkerFetch: false,
    useSystemFonts: false,
    standardFontDataUrl: `${base}pdfjs/standard_fonts/`,
    cMapUrl: `${base}pdfjs/cmaps/`,
    cMapPacked: true,
  });
}
