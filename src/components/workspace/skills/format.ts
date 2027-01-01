const utf8Encoder = new TextEncoder();

/** Count Unicode scalar values after trimming, matching the Hub's `trim().chars().count()`. */
export function countTrimmedChars(value: string): number {
  return Array.from(value.trim()).length;
}

/** Count UTF-8 bytes as stored by the Hub (without trimming). */
export function countUtf8Bytes(value: string): number {
  return utf8Encoder.encode(value).length;
}

export function formatByteCount(bytes: number): string {
  if (bytes === 0) return "0 B";
  if (bytes < 1024) return `${bytes} B`;
  return `${(bytes / 1024).toFixed(1)} KB`;
}

/** " · 2 documents" for a list row, or nothing for a skill without any. */
export function fileCountNote(count: number | undefined, noun: "document" | "script"): string | null {
  const total = count ?? 0;
  if (total <= 0) return null;
  return ` · ${total} ${total === 1 ? noun : `${noun}s`}`;
}

export function formatSkillDate(unixSeconds: number): string {
  return new Date(unixSeconds * 1000).toLocaleDateString(undefined, {
    month: "short",
    day: "numeric",
  });
}

export function formatSkillDateTime(unixSeconds: number): string {
  return new Date(unixSeconds * 1000).toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}
