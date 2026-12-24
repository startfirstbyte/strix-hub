/** A retry can be days away (a weekly limit), so the time always carries its date. */
export function retryTime(seconds: number): string {
  return new Date(seconds * 1000).toLocaleString("en-US", {
    month: "short", day: "numeric", hour: "numeric", minute: "2-digit",
  });
}
