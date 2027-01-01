// What the UI may send to the desktop log about an error: redaction, size limits and rate limits.
// Pure, so it runs under `node --test`.

/** The only fields that leave the UI. `route` is the kind of the open view, never a room code. */
export interface UiErrorReport {
  message: string;
  stack: string;
  route: string;
}

export const MAX_MESSAGE_CHARS = 500;
export const MAX_STACK_CHARS = 2000;
/** A rejection reason is often Hub or provider text, so less of it is kept. */
export const MAX_REASON_CHARS = 200;
/** Bounds the work of redaction on a huge error. */
const MAX_INPUT_CHARS = 16_000;
/** Longer quoted text may echo message or file content. Property names are shorter. */
const MAX_QUOTED_CHARS = 24;

/** Quote marks. A `'` between two letters or digits is an apostrophe, not a quote. */
const QUOTE_MARKS = [/"/g, /(?<![\p{L}\p{N}])'|'(?![\p{L}\p{N}])/gu, /`/g];
const STACK_FRAME = /\n\s+at [^\n]*:\d+:\d+\)?/;
const SOURCE_FILE = /^\.(?:[cm]?[jt]sx?|css)\b/;

/**
 * Hide everything between the first and last mark of one kind. Which marks pair up is unknown when
 * one is stray, so no pairing is trusted. An unclosed quote is hidden up to the next stack frame.
 */
function redactQuoted(text: string, mark: RegExp, cut: boolean): string {
  const at = Array.from(text.matchAll(mark), (match) => match.index);
  if (!at.length) return text;
  const start = at[0] + 1;
  let end = at[at.length - 1];
  if (cut || at.length % 2 === 1) {
    const frame = text.slice(start).search(STACK_FRAME);
    end = frame < 0 ? text.length : start + frame;
  }
  return end - start > MAX_QUOTED_CHARS ? `${text.slice(0, start)}[redacted]${text.slice(end)}` : text;
}

/** Remove credentials and text that may be user content. `cut` marks text whose end was dropped. */
export function redact(text: string, cut = false): string {
  let out = text
    // The JSON parser quotes part of its input, however short.
    .replace(/"[\s\S]{0,200}?"(?:\.\.\.)? is not valid JSON/g, '"[redacted]" is not valid JSON')
    // A `data:` URL can hold an attachment. Its payload may span lines (SVG), so drop all that
    // follows, up to the next stack frame.
    .replace(/\bdata:[\w.+-]*\/?[\w.+-]*[;,][\s\S]*?(?=\n\s+at [^\n]*:\d+:\d+\)?|$)/gi, "data:[redacted]")
    .replace(/\bBearer\s+[^\s"'`,;]+/gi, "Bearer [redacted]")
    // Hub tokens (`ah_`), member keys (`mk_`) and JSON Web Tokens.
    .replace(/\b(?:ah|mk)_[A-Za-z0-9]+/g, "[redacted]")
    .replace(/\beyJ[\w-]+\.[\w-]+\.[\w-]+/g, "[redacted]")
    // Long hex or base64-like runs. A source path in a stack frame is kept.
    .replace(/[A-Za-z0-9+/_=-]{32,}/g, (run: string, at: number, whole: string) => {
      const sourcePath = run.includes("/") && SOURCE_FILE.test(whole.slice(at + run.length));
      return /\d/.test(run) && !sourcePath ? "[redacted]" : run;
    });
  for (const mark of QUOTE_MARKS) out = redactQuoted(out, mark, cut);
  return out;
}

/** Browser notices that arrive as `error` events without being failures. */
export function isBrowserNotice(message: string): boolean {
  return message.startsWith("ResizeObserver loop");
}

/** Cut to `max` UTF-16 units without splitting a surrogate pair. */
export function truncate(text: string, max: number): string {
  if (text.length <= max) return text;
  const last = text.charCodeAt(max - 1);
  return text.slice(0, last >= 0xd800 && last <= 0xdbff ? max - 1 : max);
}

function clean(text: string, max: number): string {
  return truncate(redact(truncate(text, MAX_INPUT_CHARS), text.length > MAX_INPUT_CHARS), max);
}

/** `typeof`, with `null` and arrays told apart from other objects. */
function valueType(value: unknown): string {
  if (value === null) return "null";
  return Array.isArray(value) ? "array" : typeof value;
}

/**
 * Describe a thrown value or rejection reason. Objects other than errors are never serialized,
 * because they can hold anything.
 */
export function describeError(reason: unknown, route: string): UiErrorReport {
  try {
    if (reason instanceof Error) {
      return {
        message: clean(`${reason.name}: ${reason.message}`, MAX_MESSAGE_CHARS),
        stack: clean(reason.stack ?? "", MAX_STACK_CHARS),
        route,
      };
    }
    if (typeof reason === "string") return { message: clean(reason, MAX_REASON_CHARS), stack: "", route };
    return { message: `Non-Error value of type ${valueType(reason)}`, stack: "", route };
  } catch {
    // A getter or proxy on the thrown value can throw.
    return { message: "Unreadable error value", stack: "", route };
  }
}

export interface LimiterOptions {
  perError: number;
  total: number;
  windowMs: number;
}

/** Allow `perError` copies of one error and `total` reports in each time window. */
export function createLimiter({ perError, total, windowMs }: LimiterOptions) {
  const counts = new Map<string, number>();
  let windowStart = -Infinity;
  let sent = 0;
  return (key: string, now: number): boolean => {
    if (now - windowStart >= windowMs) {
      windowStart = now;
      sent = 0;
      counts.clear();
    }
    const count = counts.get(key) ?? 0;
    if (sent >= total || count >= perError) return false;
    sent += 1;
    counts.set(key, count + 1);
    return true;
  };
}

/**
 * Build the report function. It never throws or rejects: a failure here would reach the global
 * handlers and report itself again.
 */
export function createReporter(
  send: (report: UiErrorReport) => Promise<unknown>,
  route: () => string,
  now: () => number = Date.now,
) {
  const allow = createLimiter({ perError: 3, total: 20, windowMs: 60_000 });
  return (reason: unknown): void => {
    try {
      const report = describeError(reason, route());
      if (!allow(JSON.stringify(report), now())) return;
      // Nothing can be done about a lost report, and logging it could loop.
      void send(report).catch(() => {});
    } catch {
      // Same: the Tauri bridge can throw synchronously outside the desktop app.
    }
  };
}
