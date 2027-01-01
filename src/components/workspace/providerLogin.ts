// The pure logic of the provider log-in stream (non-react dependent) for reuse and testing.
import type { Provider } from "../../lib/api";

export const PROVIDER_UI: Record<Provider, { name: string; installHint: string; installCommand: string | null }> = {
  claude: {
    name: "Claude Code",
    installHint: "Install Claude Code:",
    installCommand: "npm install -g @anthropic-ai/claude-code",
  },
  codex: {
    name: "Codex CLI",
    installHint: "Install Codex CLI:",
    installCommand: "npm install -g @openai/codex",
  },
  antigravity: {
    name: "Antigravity CLI",
    installHint: "Install Antigravity CLI by running this in PowerShell:",
    installCommand: "irm https://antigravity.google/install.ps1 | iex",
  },
};

export type LoginPhase =
  | { kind: "idle" }
  | { kind: "starting" }
  | { kind: "browser" }
  | { kind: "code"; optional: boolean }
  | { kind: "submitting"; optional: boolean }
  | { kind: "prompt" }
  | { kind: "success"; message: string }
  | { kind: "error"; message: string };

export interface LoginState {
  phase: LoginPhase;
  url: string | null;
  logs: string;
  /** A side error does not spoil the session (does not open the browser, sends the error code...). */
  notice: string | null;
}

export const INITIAL_LOGIN: LoginState = { phase: { kind: "idle" }, url: null, logs: "", notice: null };

export type LoginAction =
  | { type: "start" }
  | { type: "output"; text: string }
  | { type: "url"; url: string }
  | { type: "needs_code"; optional: boolean }
  | { type: "needs_input" }
  | { type: "done"; success: boolean; message: string }
  | { type: "submit" }
  | { type: "submit_failed"; message: string }
  | { type: "cancel" }
  | { type: "dismiss" }
  | { type: "notice"; message: string };

/** The version is still running. */
export function isRunning(phase: LoginPhase): boolean {
  return phase.kind !== "idle" && phase.kind !== "success" && phase.kind !== "error";
}

/** What the running CLI reports. */
type CliAction = Extract<LoginAction, { type: "output" | "url" | "needs_code" | "needs_input" | "done" }>;

function cliReducer(state: LoginState, action: CliAction): LoginState {
  const { phase } = state;
  switch (action.type) {
    case "output":
      return { ...state, logs: (state.logs + action.text).slice(-8000) };
    case "url":
      return { ...state, url: action.url, phase: phase.kind === "starting" ? { kind: "browser" } : phase };
    case "needs_code":
      // Always reopen the input cell, even when sending (CLI re-quests after the wrong code).
      if (!isRunning(phase)) return state;
      return { ...state, phase: { kind: "code", optional: action.optional } };
    case "needs_input":
      if (!isRunning(phase)) return state;
      return { ...state, phase: { kind: "prompt" } };
    case "done":
      // Leave Done late after the end.
      if (!isRunning(phase)) return state;
      return { ...state, phase: action.success ? { kind: "success", message: action.message } : { kind: "error", message: action.message } };
  }
}

export function loginReducer(state: LoginState, action: LoginAction): LoginState {
  const { phase } = state;
  switch (action.type) {
    case "start":
      return { phase: { kind: "starting" }, url: null, logs: "", notice: null };
    case "output":
    case "url":
    case "needs_code":
    case "needs_input":
    case "done":
      return cliReducer(state, action);
    case "submit":
      if (phase.kind !== "code") return state;
      return { ...state, phase: { kind: "submitting", optional: phase.optional }, notice: null };
    case "submit_failed":
      if (phase.kind !== "submitting") return { ...state, notice: action.message };
      return { ...state, phase: { kind: "code", optional: phase.optional }, notice: action.message };
    case "cancel":
      return { ...state, phase: { kind: "error", message: "Sign-in cancelled." } };
    case "dismiss":
      return INITIAL_LOGIN;
    case "notice":
      return { ...state, notice: action.message };
  }
}

/** The status statement is displayed for the current login session. */
export function statusText(provider: Provider, state: LoginState): string {
  const { phase } = state;
  switch (phase.kind) {
    case "idle":
      return "";
    case "starting":
      return provider === "codex" ? "Waiting for Codex to provide a sign-in link…" : "Starting sign-in session…";
    case "browser":
      return "Continue in your browser to finish signing in.";
    case "code":
      return phase.optional
        ? "Continue in your browser. If it shows a code, paste it here."
        : "Paste the authorization code or callback URL from your browser.";
    case "submitting":
      return "Completing sign-in…";
    case "prompt":
      return "The CLI is asking a question — answer it in the terminal below.";
    case "success":
    case "error":
      return phase.message;
  }
}
