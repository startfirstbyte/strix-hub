// Pure helpers for displaying agent replies (#67). Split status prefixes, classify link
// targets as files, URLs, or unsafe text, and shorten file paths to chips.
// This module has no runtime imports and uses erasable TypeScript syntax so
// `node --test` can load it directly. See reply.test.mjs.

export type ReplyStatus = "done" | "ask" | "blocked" | "plan" | "wip";

const STATUS_RE = /^\s*(\*\*)?(DONE|ASK|BLOCKED|PLAN|WIP)\1(?=$|[\s—–:-])(?:\s*[—–:-]\s*|\s+|$)/;

/** Split the status prefix from a reply (`DONE — ...`, `ASK: ...`, `**BLOCKED** ...`). */
export function splitStatus(body: string): { status: ReplyStatus | null; rest: string } {
  const m = STATUS_RE.exec(body);
  if (!m) return { status: null, rest: body };
  return { status: m[2].toLowerCase() as ReplyStatus, rest: body.slice(m[0].length) };
}

export interface FileRef {
  /** The path to open (excluding `file://`, `#L...` and the `:12` suffix). */
  path: string;
  /** The file name is on the chip. */
  name: string;
  /** Optional line number or range, such as `185` or `185–239`. */
  lines: string | null;
  /** Absolute paths open files. Relative paths render as non-clickable chips. */
  absolute: boolean;
}

export type LinkTarget =
  | { kind: "file"; file: FileRef }
  | { kind: "url"; url: string }
  | { kind: "none" };

function safeDecode(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

/** `L185-L239`, `L185`, `L12C3-L40C1` → `185–239` / `185` / `12–40`. */
function linesFromFragment(frag: string): string | null {
  const m = /^L(\d+)(?:C\d+)?(?:-L?(\d+)(?:C\d+)?)?$/i.exec(frag);
  if (!m) return null;
  return m[2] && m[2] !== m[1] ? `${m[1]}–${m[2]}` : m[1];
}

function baseName(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? path;
}

const WIN_DRIVE = /^[A-Za-z]:[\\/]/;

function isAbsolutePath(p: string): boolean {
  return p.startsWith("/") || WIN_DRIVE.test(p) || p.startsWith("\\\\");
}

/** The ceiling track (no scheme), may be accompanied by `#L12-L40` or `:12` / `:12-40`. */
function fileFromPath(raw: string): FileRef | null {
  let path = raw;
  let lines: string | null = null;
  const hash = path.indexOf("#");
  if (hash >= 0) {
    lines = linesFromFragment(path.slice(hash + 1));
    path = path.slice(0, hash);
  }
  const suffix = /:(\d+)(?:[-–](\d+))?(?::\d+)?$/.exec(path);
  if (suffix && !/^[A-Za-z]$/.test(path.slice(0, suffix.index))) {
    if (!lines) lines = suffix[2] && suffix[2] !== suffix[1] ? `${suffix[1]}–${suffix[2]}` : suffix[1];
    path = path.slice(0, suffix.index);
  }
  path = safeDecode(path);
  if (!path) return null;
  return { path, name: baseName(path), lines, absolute: isAbsolutePath(path) };
}

/** `file:///C:/a%20b/x.rs#L1-L2` → `C:/a b/x.rs`; `file:///Users/x.rs` → `/Users/x.rs`. */
function fileFromUrl(url: URL): FileRef | null {
  let path = safeDecode(url.pathname);
  if (/^\/[A-Za-z]:[\\/]/.test(path)) path = path.slice(1);
  if (url.hostname && url.hostname !== "localhost") path = `//${url.hostname}${path}`;
  if (!path || path === "/") return null;
  const lines = url.hash ? linesFromFragment(url.hash.slice(1)) : null;
  return { path, name: baseName(path), lines, absolute: true };
}

/** The self-control and white space are ignored by the browser when reading the scheme. */
// eslint-disable-next-line no-control-regex -- matching control characters is the point.
const CONTROL = /[\u0000-\u0020\u007f]/g;

/**
 * Classify the href of a Markdown link. Only `http:`, `https:`, `file:` and the bare track
 * is considered a link; any other scheme (`javascript:`, `data:`, `vbscript:`...) is a common word.
 */
export function linkTarget(href: string | null | undefined): LinkTarget {
  const raw = (href ?? "").trim();
  if (!raw) return { kind: "none" };
  const compact = raw.replace(CONTROL, "");
  const scheme = /^([A-Za-z][A-Za-z0-9+.-]*):/.exec(compact);
  // `C:\...` or `C:/...` is a Windows drive, not a `c:` scheme.
  if (scheme && !WIN_DRIVE.test(compact)) {
    let url: URL;
    try {
      url = new URL(compact);
    } catch {
      return { kind: "none" };
    }
    if (url.protocol === "http:" || url.protocol === "https:") return { kind: "url", url: url.href };
    if (url.protocol === "file:") {
      const file = fileFromUrl(url);
      return file ? { kind: "file", file } : { kind: "none" };
    }
    return { kind: "none" };
  }
  if (raw.startsWith("#") || raw.startsWith("?") || raw.startsWith("//")) return { kind: "none" };
  const file = fileFromPath(raw);
  return file ? { kind: "file", file } : { kind: "none" };
}
