// What the in-page viewer can show of a file, from its name alone.
//
// A file here is a stranger's bytes more often than not: a sender's
// attachment, or what a run wrote. So the viewer never hands one to the
// browser to open as a document. A picture is an `<img>`, a PDF is parsed by
// script and painted onto canvases (`pdf-pages.js`), and text is a text
// node. Anything else is offered as a download, as before.

const KINDS = [
  ['image', /\.(?:png|jpe?g|gif|webp)$/i],
  ['pdf', /\.pdf$/i],
  ['text', /\.(?:txt|csv|tsv|md|log|json)$/i],
];

/** `'image' | 'pdf' | 'text' | null` for a file name. */
export function viewKind(name) {
  if (typeof name !== 'string') return null;
  for (const [kind, shape] of KINDS) if (shape.test(name)) return kind;
  return null;
}

/** The most bytes the viewer reads into the page for a PDF or a text file. */
export const MAX_VIEW_BYTES = 25 * 1024 * 1024;

/** The most text shown; the rest is a download. */
export const MAX_TEXT_CHARS = 400_000;

/** The most pages painted; a longer PDF says how many it has. */
export const MAX_PAGES = 60;

/** The most pixels one painted page may have. */
export const MAX_AREA = 12_000_000;

/**
 * The most pixels all the painted pages may have together. Every page
 * stays on screen until the viewer closes, and a phone's browser gives a
 * page a fixed allowance of canvas memory (four bytes a pixel): past it,
 * earlier pages go blank with nothing said.
 */
export const MAX_TOTAL_AREA = 64_000_000;

/**
 * The most pixels each of `pages` painted pages may have, so that all of
 * them together stay inside `MAX_TOTAL_AREA`. A short PDF gets full
 * sharpness; a long one is painted a little softer, never partly blank.
 */
export function pageArea(pages) {
  return Math.min(MAX_AREA, MAX_TOTAL_AREA / Math.max(1, Math.min(pages || 1, MAX_PAGES)));
}

/**
 * The scale a page is painted at: wide enough for the column at the
 * screen's density, and never past `maxArea` pixels.
 */
export function pageScale(pageWidth, pageHeight, columnWidth, density, maxArea = MAX_AREA) {
  if (!(pageWidth > 0) || !(pageHeight > 0) || !(columnWidth > 0)) return 1;
  let scale = (columnWidth / pageWidth) * Math.min(Math.max(density || 1, 1), 3);
  const area = pageWidth * pageHeight * scale * scale;
  if (area > maxArea) scale *= Math.sqrt(maxArea / area);
  return scale;
}
