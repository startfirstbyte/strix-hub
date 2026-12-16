import { invoke } from "@tauri-apps/api/core";
import { call, enc } from "./client.ts";

export type Provider = "claude" | "antigravity" | "codex";

export type LoginEvent =
  | { kind: "output"; provider: Provider; session: number; text: string }
  | { kind: "url"; provider: Provider; session: number; url: string }
  | { kind: "needs_code"; provider: Provider; session: number; optional: boolean }
  | { kind: "needs_input"; provider: Provider; session: number }
  | { kind: "done"; provider: Provider; session: number; success: boolean; message: string | null };

export interface CliInfo {
  provider: Provider;
  path: string | null;
  version: string | null;
  models: string[];
  /** Logged in yet; `null` when CLI does not report. */
  logged_in: boolean | null;
  /** Registration deadline (ISO 8601) if specified by the CLI. */
  login_expires_at: string | null;
  /** The model the CLI uses when none is chosen, if its settings name one. */
  default_model: string | null;
  /** The effort the CLI uses when none is chosen, if its settings name one. */
  default_effort: string | null;
}

export interface UsageWindow {
  window_minutes: number;
  used_percent: number;
  /** Unix seconds. */
  resets_at: number | null;
}

/** Windows that share one quota, such as a model family. */
export interface UsageGroup {
  name: string | null;
  note: string | null;
  windows: UsageWindow[];
}

export interface ProviderUsage {
  provider: Provider;
  status: "ok" | "stale" | "not_installed" | "signed_out" | "unavailable";
  plan: string | null;
  groups: UsageGroup[];
  /** Unix seconds at which `groups` was read. */
  checked_at: number;
  message: string | null;
}

export const EFFORTS: Record<Provider, { id: string; label: string }[]> = {
  codex: [
    { id: "low", label: "Low" },
    { id: "medium", label: "Med" },
    { id: "high", label: "High" },
    { id: "xhigh", label: "XHigh" },
  ],
  claude: [
    { id: "low", label: "Low" },
    { id: "medium", label: "Med" },
    { id: "high", label: "High" },
    { id: "xhigh", label: "XHigh" },
    { id: "max", label: "Max" },
  ],
  antigravity: [
    { id: "low", label: "Low" },
    { id: "medium", label: "Med" },
    { id: "high", label: "High" },
    { id: "xhigh", label: "XHigh" },
    { id: "max", label: "Max" },
  ],
};

export const providersApi = {
  /** Run the provider's CLI through ConPTY/PTY right in the app to log in. */
  startLogin: (provider: Provider, session: number) =>
    invoke<void>("start_login", { provider, session }),
  /** Send the key/copy to the PTY login session running. */
  sendLoginInput: (provider: Provider, input: string) =>
    invoke<void>("send_login_input", { provider, input }),
  /** The PTY log-in session is running. */
  cancelLogin: (provider: Provider) => invoke<void>("cancel_login", { provider }),
  providers: (refresh = false) => call<CliInfo[]>("GET", `/providers${refresh ? "?refresh=1" : ""}`),
  /** Account limits from the provider's CLI; `refresh` skips the Hub's cache. */
  providerUsage: (provider: Provider, refresh = false) =>
    call<ProviderUsage>("GET", `/providers/${enc(provider)}/usage${refresh ? "?refresh=1" : ""}`),
  /** The probe is back to a provider. */
  refreshProvider: (provider: Provider) => call<CliInfo>("POST", `/providers/${enc(provider)}/refresh`),
};
