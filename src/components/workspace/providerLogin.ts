// Logic thuần của luồng đăng nhập provider (không phụ thuộc React) để dùng lại và test.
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
  /** Lỗi phụ không làm hỏng phiên (không mở được trình duyệt, gửi mã lỗi...). */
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

/** Phiên còn đang chạy (chưa có kết quả cuối). */
export function isRunning(phase: LoginPhase): boolean {
  return phase.kind !== "idle" && phase.kind !== "success" && phase.kind !== "error";
}

export function loginReducer(state: LoginState, action: LoginAction): LoginState {
  const { phase } = state;
  switch (action.type) {
    case "start":
      return { phase: { kind: "starting" }, url: null, logs: "", notice: null };
    case "output":
      return { ...state, logs: (state.logs + action.text).slice(-8000) };
    case "url":
      return { ...state, url: action.url, phase: phase.kind === "starting" ? { kind: "browser" } : phase };
    case "needs_code":
      // Luôn mở lại ô nhập, kể cả khi đang gửi (CLI hỏi lại sau mã sai).
      if (!isRunning(phase)) return state;
      return { ...state, phase: { kind: "code", optional: action.optional } };
    case "needs_input":
      if (!isRunning(phase)) return state;
      return { ...state, phase: { kind: "prompt" } };
    case "done":
      // Bỏ qua Done muộn sau khi đã huỷ/kết thúc.
      if (!isRunning(phase)) return state;
      return { ...state, phase: action.success ? { kind: "success", message: action.message } : { kind: "error", message: action.message } };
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

/** Câu trạng thái hiển thị cho phiên đăng nhập hiện tại. */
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
