import type { Provider } from "../../lib/api";

export interface AgentModel {
  model: string | null;
  effort: string | null;
}

/** What a new agent starts on, so it never runs on an unnamed default. */
const STARTING_MODEL: Record<Provider, AgentModel> = {
  claude: { model: "sonnet", effort: "medium" },
  antigravity: { model: "gemini-4-neon-medium", effort: null },
  codex: { model: "gpt-6.2-sol", effort: "medium" },
};

const EFFORT_IN_NAME = /-(low|medium|high|xhigh|max)$/;

/** The picked model, else the provider's starting model, else the first one its CLI lists. */
export function resolveAgentModel(provider: Provider, models: readonly string[] | undefined, selection: AgentModel | null): AgentModel {
  if (selection) return selection;
  const listed = models ?? [];
  const start = STARTING_MODEL[provider];
  // A catalog that lacks the starting model means this CLI is a different version: use what it lists.
  if (start.model && (listed.length === 0 || listed.includes(start.model) || provider === "codex")) return start;
  const first = listed.find((model) => provider !== "codex" || model !== "default");
  if (!first) return { model: null, effort: "high" };
  return { model: first, effort: EFFORT_IN_NAME.test(first) ? null : "high" };
}
