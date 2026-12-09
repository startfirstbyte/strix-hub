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

/** Phần mở rộng mà trình mở mặc định của hệ điều hành sẽ chạy thay vì mở để xem. */
const EXECUTABLE = new Set([
  "exe", "bat", "cmd", "com", "ps1", "psm1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "msi", "msp",
  "scr", "hta", "lnk", "pif", "cpl", "reg", "jar", "app", "command", "sh", "pkg", "dmg", "workflow",
  "terminal", "url", "webloc", "desktop", "appimage", "run", "py", "pyw", "pyz", "rb", "pl", "chm",
  "application", "appref-ms", "msc", "gadget", "inf", "ws", "scf", "settingcontent-ms", "library-ms",
]);

/** File có thể bị chạy khi mở bằng chương trình mặc định: chỉ nên hiện trong thư mục. */
export function isExecutable(path: string): boolean {
  const name = baseName(path).toLowerCase();
  const dot = name.lastIndexOf(".");
  return dot > 0 && EXECUTABLE.has(name.slice(dot + 1));
}

/** Đuôi file chữ được mở thẳng. Giữ khớp với `TEXT_EXTENSIONS` trong `src-tauri/src/open_file.rs`,
 * nơi kiểm tra thật sự trước khi mở. */
const TEXT_EXTENSIONS = new Set([
  "txt", "text", "md", "markdown", "mdx", "rst", "adoc", "org", "log", "csv", "tsv", "json",
  "jsonc", "json5", "jsonl", "ndjson", "yaml", "yml", "toml", "ini", "cfg", "conf", "properties",
  "env", "lock", "xml", "sql", "graphql", "gql", "proto", "rs", "ts", "tsx", "jsx", "mts", "cts",
  "go", "java", "kt", "kts", "swift", "c", "h", "cc", "cpp", "cxx", "hpp", "hh", "cs", "fs",
  "m", "mm", "scala", "dart", "lua", "r", "ex", "exs", "erl", "hs", "ml", "zig", "nim", "css",
  "scss", "sass", "less", "vue", "svelte", "astro", "gradle", "cmake", "dockerfile", "diff",
  "patch", "tex", "bib", "gitignore", "gitattributes", "editorconfig", "prisma", "tf", "hcl",
]);
const TEXT_NAMES = new Set(["makefile", "dockerfile", "license", "readme", "changelog", "notice"]);

export type FileAction = "open" | "reveal" | "none";

/**
 * Bấm file chip thì làm gì: file chữ đọc được thì mở thẳng, file chạy được thì không làm gì,
 * file khác (ảnh, pdf, docx...) thì chỉ hiện trong thư mục.
 */
export function fileAction(path: string): FileAction {
  if (isExecutable(path)) return "none";
  const name = baseName(path).toLowerCase();
  const dot = name.lastIndexOf(".");
  if (dot < 0) return TEXT_NAMES.has(name) ? "open" : "reveal";
  return TEXT_EXTENSIONS.has(name.slice(dot + 1)) ? "open" : "reveal";
}
