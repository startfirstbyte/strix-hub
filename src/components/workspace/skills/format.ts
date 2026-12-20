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
