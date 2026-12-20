// Pure helpers for chat mentions of Canvas artboards. This module has no runtime imports
// and uses erasable TypeScript syntax so `node --test` can load it directly. See canvasRef.test.mjs.

export interface CanvasRef {
  page: string;
  file: string;
}

export type CanvasTextPart = string | { path: string; ref: CanvasRef };

const CANVAS_DIR = ".strix/canvas/";
const LINE_SUFFIX = /:\d+(?:-\d+)?(?::\d+)?$/;
const DRIVE_LETTER = /^[a-z]:/i;
const NAME_FORBIDDEN = /[/:<>*?"|]/;
/** Text that cannot be part of an artboard path written in prose. */
const CANDIDATE = /[^\s"'`()<>[\]{}|*@,]+/g;
const TRAILING_PUNCTUATION = /[.;:!?…]+$/;

function isName(segment: string): boolean {
  return segment !== "" && !segment.startsWith(".") && !NAME_FORBIDDEN.test(segment);
}

function underFolder(path: string, folder: string | null): string | null {
  if (!folder) return null;
  const root = `${folder.replaceAll("\\", "/").replace(/\/+$/, "")}/`;
  if (root === "/") return null;
  const insensitive = DRIVE_LETTER.test(root);
  const head = path.slice(0, root.length);
  const same = insensitive ? head.toLowerCase() === root.toLowerCase() : head === root;
  return same ? path.slice(root.length) : null;
}

/** Artboard a path names, or null. Absolute paths count only inside the room's project folder. */
export function canvasRefFromPath(path: string, folder: string | null): CanvasRef | null {
  const normalized = path.trim().replaceAll("\\", "/").replace(LINE_SUFFIX, "");
  const relative = underFolder(normalized, folder) ?? normalized.replace(/^\.?\//, "");
  if (!relative.startsWith(CANVAS_DIR)) return null;
  const [page, file, ...rest] = relative.slice(CANVAS_DIR.length).split("/");
  if (rest.length || !isName(page) || !isName(file ?? "") || !/\.html$/i.test(file)) return null;
  return { page, file };
}

/** Split plain text around the artboard paths it mentions. */
export function splitCanvasRefs(text: string, folder: string | null): CanvasTextPart[] {
  const parts: CanvasTextPart[] = [];
  let last = 0;
  for (const match of text.matchAll(CANDIDATE)) {
    const run = match[0];
    if (!run.includes(CANVAS_DIR) && !run.includes(CANVAS_DIR.replaceAll("/", "\\"))) continue;
    const path = run.replace(TRAILING_PUNCTUATION, "");
    const ref = canvasRefFromPath(path, folder);
    if (!ref) continue;
    if (match.index > last) parts.push(text.slice(last, match.index));
    parts.push({ path, ref });
    last = match.index + path.length;
  }
  if (last < text.length) parts.push(text.slice(last));
  return parts.length ? parts : [text];
}
