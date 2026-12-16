import type { CliInfo, Provider } from "../lib/api";
import { indexProviders, PROVIDERS } from "../lib/providers";

const CACHE_KEY = "strix.models.v2";

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function decodeEntry(provider: Provider, value: unknown): CliInfo | undefined {
  if (!isRecord(value) || value.provider !== provider) return;
  const { path, version, models, logged_in, login_expires_at, default_model, default_effort } = value;
  if (!(path === null || typeof path === "string")) return;
  if (!Array.isArray(models) || !models.every((model) => typeof model === "string")) return;
  return {
    provider,
    path,
    models,
    version: typeof version === "string" ? version : null,
    logged_in: typeof logged_in === "boolean" ? logged_in : null,
    login_expires_at: typeof login_expires_at === "string" ? login_expires_at : null,
    default_model: typeof default_model === "string" ? default_model : null,
    default_effort: typeof default_effort === "string" ? default_effort : null,
  };
}

export function decodeProviderCache(value: unknown) {
  const list: CliInfo[] = [];
  if (isRecord(value)) {
    for (const { id } of PROVIDERS) {
      const cli = decodeEntry(id, value[id]);
      if (cli) list.push(cli);
    }
  }
  return indexProviders(list);
}

export function readProviderCache() {
  try {
    const data: unknown = JSON.parse(localStorage.getItem(CACHE_KEY) ?? "null");
    return decodeProviderCache(data);
  } catch {
    return indexProviders([]);
  }
}

export function writeProviderCache(providers: ReturnType<typeof indexProviders>) {
  try {
    localStorage.setItem(CACHE_KEY, JSON.stringify(providers));
  } catch {
    // Cached suggestions are optional when local storage is unavailable.
  }
}
