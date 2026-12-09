// Hàm thuần cho việc hiển thị phản hồi của agent (#67): tách tiền tố trạng thái, phân loại
// link (file / web / không an toàn) và rút gọn đường dẫn file thành chip.
// File này không import gì lúc chạy và chỉ dùng cú pháp TS xoá được, để `node --test`
// chạy thẳng được (xem reply.test.mjs).

export type ReplyStatus = "done" | "ask" | "blocked" | "plan" | "wip";

const STATUS_RE = /^\s*(\*\*)?(DONE|ASK|BLOCKED|PLAN|WIP)\1(?=$|[\s—–:\-])(?:\s*[—–:\-]\s*|\s+|$)/;

/** Tách tiền tố trạng thái ở đầu tin (`DONE — ...`, `ASK: ...`, `**BLOCKED** ...`). */
export function splitStatus(body: string): { status: ReplyStatus | null; rest: string } {
  const m = STATUS_RE.exec(body);
  if (!m) return { status: null, rest: body };
  return { status: m[2].toLowerCase() as ReplyStatus, rest: body.slice(m[0].length) };
}

export interface FileRef {
  /** Đường dẫn để mở (đã bỏ `file://`, `#L...` và hậu tố `:12`). */
  path: string;
  /** Tên file hiện trên chip. */
  name: string;
  /** Khoảng dòng dạng `185–239` hoặc `185`, nếu có. */
  lines: string | null;
  /** Đường dẫn tuyệt đối thì mở được; đường dẫn tương đối chỉ hiện chip, không bấm được. */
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

/** Đường dẫn trần (không scheme), có thể kèm `#L12-L40` hoặc `:12` / `:12-40`. */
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

/** Ký tự điều khiển và khoảng trắng bị trình duyệt bỏ qua khi đọc scheme. */
const CONTROL = /[\u0000-\u0020\u007f]/g;

/**
 * Phân loại href của một link Markdown. Chỉ `http:`, `https:`, `file:` và đường dẫn trần
 * được coi là link; mọi scheme khác (`javascript:`, `data:`, `vbscript:`...) thành chữ thường.
 */
export function linkTarget(href: string | null | undefined): LinkTarget {
  const raw = (href ?? "").trim();
  if (!raw) return { kind: "none" };
  const compact = raw.replace(CONTROL, "");
  const scheme = /^([A-Za-z][A-Za-z0-9+.\-]*):/.exec(compact);
  // `C:\...` hay `C:/...` là ổ đĩa Windows, không phải scheme `c:`.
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
