// PDF.js, loaded when the first PDF is opened and not before.
//
// The file is parsed in a worker and painted to canvases. Nothing of it is
// given to the browser's own PDF reader, and nothing in it runs: no script
// (PDF.js runs a document's script only in a sandbox this app never loads),
// no XFA form, no eval, and no fetch of its own. Its links are paint, not
// links. The fonts and character maps PDF.js needs for a file that embeds
// none are this app's own files, copied into the build (`vite.config.js`).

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
    isEvalSupported: false,
    enableXfa: false,
    useWasm: false,
    useWorkerFetch: false,
    useSystemFonts: false,
    standardFontDataUrl: `${base}pdfjs/standard_fonts/`,
    cMapUrl: `${base}pdfjs/cmaps/`,
    cMapPacked: true,
  });
}
