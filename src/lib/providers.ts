import type { CliInfo, Provider } from "./api";

interface ProviderMeta {
  id: Provider;
  app: "claude_code" | "antigravity" | "codex";
  title: string;
  subtitle: string;
  dotClass: string;
  missingMessage: string;
}

export const PROVIDERS: readonly ProviderMeta[] = [
  {
    id: "claude",
    app: "claude_code",
    title: "Claude",
    subtitle: "Claude Code",
    dotClass: "c-claude",
    missingMessage: "Claude Code is not installed on this computer.",
  },
  {
    id: "antigravity",
    app: "antigravity",
    title: "Antigravity",
    subtitle: "agy",
    dotClass: "c-agy",
    missingMessage: "Antigravity CLI (agy) is not installed on this computer.",
  },
  {
    id: "codex",
    app: "codex",
    title: "Codex",
    subtitle: "Codex CLI",
    dotClass: "c-codex",
    missingMessage: "Codex CLI is not installed on this computer.",
  },
];

export function indexProviders(list: readonly CliInfo[]): Record<Provider, CliInfo | undefined> {
  return {
    claude: list.find((cli) => cli.provider === "claude"),
    antigravity: list.find((cli) => cli.provider === "antigravity"),
    codex: list.find((cli) => cli.provider === "codex"),
  };
}

/** True when no provider is installed and signed in. An unknown sign-in status counts as connected. */
export function noProviderConnected(list: readonly CliInfo[]): boolean {
  return list.every((cli) => !cli.path || cli.logged_in === false);
}
