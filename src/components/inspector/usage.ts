import type { ProviderUsage, RoomModelUsage, RoomUnmeasuredUsage, UsageWindow } from "../../lib/api";
import { PROVIDERS } from "../../lib/providers.ts";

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

const TOKEN_UNITS = [["K", 1e3], ["M", 1e6], ["B", 1e9]] as const;

/** A token count in at most four characters: 999, 4.7K, 150K, 1.3M. A count never rounds up into "1000K". */
export function tokenCount(count: number): string {
  if (count < 1000) return String(count);
  for (const [index, [suffix, size]] of TOKEN_UNITS.entries()) {
    const tenths = Math.round(count / (size / 10));
    if (tenths < 100) return `${tenths / 10}${suffix}`;
    const whole = Math.round(count / size);
    if (whole < 1000 || index === TOKEN_UNITS.length - 1) return `${whole}${suffix}`;
  }
  return String(count);
}

/** The API list price of a model's tokens. It is not what a subscription is billed. */
export function listPrice(cost: number | null): string {
  if (cost === null) return "—";
  if (cost > 0 && cost < 0.01) return "<$0.01";
  return `$${cost.toFixed(2)}`;
}

/** A model id without the vendor prefix. A run that did not name its model used the provider's default. */
export function modelName(model: string | null): string {
  return model === null ? "Default model" : model.replace(/^claude-/, "");
}

const providerTitle = (id: string) => PROVIDERS.find((meta) => meta.id === id)?.title ?? id;

/** The hover text of a model row: the full name, the turns, and the exact counts. */
export function modelDetails(usage: RoomModelUsage): string {
  const turns = `${usage.turns} ${usage.turns === 1 ? "turn" : "turns"}`;
  const exact = (count: number) => count.toLocaleString("en-US");
  return [
    `${providerTitle(usage.provider)} · ${usage.model ?? "Default model"} · ${turns}`,
    `Input ${exact(usage.input_tokens)} (cached ${exact(usage.cached_tokens)})`,
    `Output ${exact(usage.output_tokens)}`,
  ].join("\n");
}

/** The Claude cost of the room: only when more than one row has a cost and every Claude row has one. */
export function claudeTotal(models: readonly RoomModelUsage[]): number | null {
  const claude = models.filter((usage) => usage.provider === "claude");
  const costs = claude.flatMap((usage) => (usage.cost_usd === null ? [] : [usage.cost_usd]));
  const costed = models.filter((usage) => usage.cost_usd !== null);
  if (costed.length < 2 || costs.length !== claude.length) return null;
  return costs.reduce((sum, cost) => sum + cost, 0);
}

/** "Not counted: 2 Codex turns, 1 Claude turn." for the turns that left no figures. */
export function unmeasuredText(unmeasured: readonly RoomUnmeasuredUsage[]): string | null {
  const parts = unmeasured
    .filter((entry) => entry.turns > 0)
    .map((entry) => `${entry.turns} ${providerTitle(entry.provider)} ${entry.turns === 1 ? "turn" : "turns"}`);
  return parts.length ? `Not counted: ${parts.join(", ")}.` : null;
}
