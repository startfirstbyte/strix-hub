import { EFFORTS, type CliInfo, type Provider } from "../../lib/api";

const EFFORT_SUFFIX = /^(.+)-(low|medium|high|xhigh|max)$/;
const EFFORT_ORDER = ["low", "medium", "high", "xhigh", "max"];
const EFFORT_LABEL: Record<string, string> = { low: "Low", medium: "Med", high: "High", xhigh: "XHigh", max: "Max" };

/**
 * The `gemini-4-neon-high` → `gemini-4-neon` line, effort `high`.
 * The model of agy already has effort in the name, so the UI chooses the line and then the level.
 * Instead of having both long lists and separate Effort cells.
 */
function modelFamilies(models: string[]): { order: string[]; variants: Map<string, string[]> } {
  const order: string[] = [];
  const variants = new Map<string, string[]>();
  for (const m of models) {
    const hit = EFFORT_SUFFIX.exec(m);
    const base = hit ? hit[1] : m;
    let levels = variants.get(base);
    if (!levels) {
      levels = [];
      variants.set(base, levels);
      order.push(base);
    }
    if (hit) levels.push(hit[2]);
  }
  for (const list of variants.values()) {
    list.sort((a, b) => EFFORT_ORDER.indexOf(a) - EFFORT_ORDER.indexOf(b));
  }
  return { order, variants };
}

/** The level to use on another line: the wanted one if that line has it, else high, else its first. */
function levelForFamily(levels: string[], want: string | null): string {
  if (want && levels.includes(want)) return want;
  return levels.includes("high") ? "high" : levels[0];
}

/** The line and level of a model named after one of its line's levels; otherwise the whole name is the line. */
function splitModel(model: string | null, variants: Map<string, string[]>): { family: string; level: string | null } {
  const hit = model ? EFFORT_SUFFIX.exec(model) : null;
  if (hit && variants.get(hit[1])?.includes(hit[2])) return { family: hit[1], level: hit[2] };
  return { family: model ?? "", level: null };
}

/** The text that stands for leaving the model to the CLI. */
export function defaultModelLabel(defaultModel: string | null | undefined, compact: boolean, isCodex: boolean): string {
  if (defaultModel) return `${defaultModel} (default)`;
  if (compact) return "Default model";
  return isCodex ? "Default (Codex CLI)" : "Default";
}

/** The text that stands for leaving the effort to the CLI. */
function defaultEffortLabel(defaultEffort: string | null | undefined): string {
  if (!defaultEffort) return "Default";
  return `Default (${EFFORT_LABEL[defaultEffort] ?? defaultEffort})`;
}

/** What the model and effort controls offer and show, read from the CLI's model list. */
export function readModelChoice(
  provider: Provider,
  cli: CliInfo | undefined,
  model: string | null,
  effort: string | null,
) {
  const isCodex = provider === "codex";
  const cliModels = (cli?.models ?? []).filter((listed) => !isCodex || listed !== "default");
  const { order, variants } = isCodex
    ? { order: cliModels, variants: new Map<string, string[]>() }
    : modelFamilies(cliModels);
  // The model is selecting which line, to what extent (only if the variation is in the list).
  const { family, level: modelEffort } = splitModel(model, variants);
  const familyEfforts = family ? (variants.get(family) ?? []) : [];
  const effortInName = familyEfforts.length > 0;
  const levels = effortInName
    // Effort lies in the model name: each level is a real variation of this line.
    ? familyEfforts.map((id) => ({ id, label: EFFORT_LABEL[id] ?? id }))
    // Model not carrying level in name (including Default of agy): select separate effort, Hub transmitting `--effort`.
    : [{ id: "", label: defaultEffortLabel(cli?.default_effort) }, ...EFFORTS[provider]];
  return {
    cliModels,
    order,
    variants,
    family,
    modelEffort,
    effortInName,
    levels,
    activeLevel: (effortInName ? modelEffort : effort) ?? "",
    /** A family can be set without a level, which none of its options stands for. */
    needsLevel: effortInName && !modelEffort,
    hasCustomModel: Boolean(model && !order.includes(family)),
  };
}

export type ModelChoice = ReturnType<typeof readModelChoice>;

/** The model and effort to save after picking another line. */
export function pickedFamily(choice: ModelChoice, next: string, effort: string | null): [string | null, string | null] {
  if (!next) return [null, effort];
  const levels = choice.variants.get(next) ?? [];
  if (levels.length === 0) return [next, effort];
  // Keep the level you're choosing if there's a new line, or take high, or no more, head level.
  return [`${next}-${levelForFamily(levels, choice.modelEffort ?? effort)}`, null];
}

/** The model and effort to save after picking a level. */
export function pickedEffort(choice: ModelChoice, next: string, model: string | null): [string | null, string | null] {
  if (choice.effortInName) return [`${choice.family}-${next}`, null];
  return [model, next || null];
}
