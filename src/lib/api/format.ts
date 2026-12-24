export function timeOf(ts: number): string {
  return new Date(ts * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

/** A retry can be days away (a weekly limit), so the time always carries its date. */
export function retryTime(seconds: number): string {
  return new Date(seconds * 1000).toLocaleString("en-US", {
    month: "short", day: "numeric", hour: "numeric", minute: "2-digit",
  });
}

/** Typically type and subtract to filter search for Vietnamese/English labels without distinguishing between regular flowers or signs. */
export function foldText(s: string): string {
  return s
    .normalize("NFD")
    .replace(/\p{Diacritic}/gu, "")
    .replace(/[đĐ]/g, "d")
    .toLowerCase();
}
