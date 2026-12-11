import type { Provider } from "../../lib/api";

export interface AgentModel {
  model: string | null;
  effort: string | null;
}

export function resolveAgentModel(provider: Provider, firstModel: string | undefined, selection: AgentModel | null): AgentModel {
  if (selection) return selection;
  const model = provider === "codex" && firstModel === "default" ? null : firstModel || null;
  return { model, effort: model && /-(low|medium|high|xhigh|max)$/.test(model) ? null : "high" };
}
