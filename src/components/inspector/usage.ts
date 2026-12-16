import type { ProviderUsage, UsageWindow } from "../../lib/api";

const WARN_PERCENT = 80;

export type UsageLevel = "warn" | "err" | null;

export function usageLevel(percent: number): UsageLevel {
  if (percent >= 100) return "err";
  return percent >= WARN_PERCENT ? "warn" : null;
}

/** A window that has reset since it was read no longer says how much is used. */
export function hasReset(window: UsageWindow, now: number): boolean {
  return window.resets_at !== null && window.resets_at * 1000 <= now;
}

export function windowName(minutes: number): string {
  if (minutes === 7 * 24 * 60) return "Week";
  if (minutes % (24 * 60) === 0) return `${minutes / (24 * 60)} days`;
  return `${Math.round(minutes / 60)} hours`;
}

export function clockTime(seconds: number): string {
  return new Date(seconds * 1000).toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" });
}

function resetMoment(seconds: number, now: number): string {
  const at = new Date(seconds * 1000);
  if (at.toDateString() === new Date(now).toDateString()) {
    const minutes = Math.max(1, Math.round((seconds * 1000 - now) / 60_000));
    const wait = minutes < 60 ? `${minutes}m` : `${Math.floor(minutes / 60)}h ${minutes % 60}m`;
    return `${clockTime(seconds)} · in ${wait}`;
  }
  const day = at.toLocaleDateString("en-US", { weekday: "short", month: "short", day: "numeric" });
  return `${day}, ${clockTime(seconds)}`;
}

export function resetText(window: UsageWindow, now: number): string | null {
  if (window.resets_at === null) return null;
  if (hasReset(window, now)) return `Window reset at ${clockTime(window.resets_at)}. No newer data.`;
  const moment = resetMoment(window.resets_at, now);
  return window.used_percent >= 100 ? `Limit reached · resets ${moment}` : `Resets ${moment}`;
}

/** The fullest window that has not reset, when it is near or at its limit. */
export function usageAlert(usages: { title: string; usage: ProviderUsage | undefined }[], now: number) {
  let worst: { percent: number; text: string } | null = null;
  for (const { title, usage } of usages) {
    for (const group of usage?.groups ?? []) {
      for (const window of group.windows) {
        if (hasReset(window, now) || window.used_percent <= (worst?.percent ?? WARN_PERCENT - 1)) continue;
        const name = [title, group.name, windowName(window.window_minutes)].filter(Boolean).join(" ");
        const state = window.used_percent >= 100 ? "limit reached" : `${window.used_percent}% used`;
        worst = { percent: window.used_percent, text: `${name}: ${state}` };
      }
    }
  }
  return worst && { level: usageLevel(worst.percent), text: worst.text };
}
