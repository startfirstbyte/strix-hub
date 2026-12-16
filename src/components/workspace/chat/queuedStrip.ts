import type { QueuedRequest } from "../../../lib/api";

/** One short line for the strip above the composer: who waits, why, and the start of the request. */
export function queuedLine(request: QueuedRequest): { tag: string; text: string } {
  const tag = request.reason === "retry" ? "Waiting to retry" : "Queued";
  const preview = request.preview.trim();
  return { tag, text: `${request.label}: ${preview || "(attachment)"}` };
}
