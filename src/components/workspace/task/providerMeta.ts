import type { Member } from "../../../lib/api";

export function providerMeta(provider: string, member?: Member): { name: string; colorClass: string } {
  const norm = provider.trim().toLowerCase();
  if (norm === "claude" || norm === "claude_code") {
    return { name: "Claude", colorClass: "c-claude" };
  }
  if (norm === "codex" || member?.app === "codex") return { name: "Codex", colorClass: "c-codex" };
  if (norm === "antigravity") {
    return { name: "Antigravity", colorClass: "c-agy" };
  }
  if (member?.app === "claude_code") {
    return { name: provider || "Claude", colorClass: "c-claude" };
  }
  if (member?.app === "antigravity") {
    return { name: provider || "Antigravity", colorClass: "c-agy" };
  }
  return { name: provider, colorClass: "" };
}
