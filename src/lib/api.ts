// Call the Hub via the Tauri `api` command.
import { invoke, convertFileSrc } from "@tauri-apps/api/core";
import type { UiErrorReport } from "./uiErrorReport";

export type Mode = "review" | "auto";
export type RoomPermissionMode = "auto" | "manual" | "accept_edits" | "full_access";
export type PermissionModeMessages = Partial<Record<RoomPermissionMode, string[]>>;

export interface RoomInfo {
  id: number;
  code: string;
  name: string;
  goal: string;
  mode: Mode;
  permission_mode: RoomPermissionMode | null;
  flow: "roles" | "labels";
  project: string | null;
  folder: string | null;
  /** License request number waiting for user approval. */
  pending_permissions: number;
  /** Project ID of the room (see permission rule); missing if the Hub has not yet paid. */
  project_id?: number | null;
  /** The user has the room in the top left of the menu. */
  pinned: boolean;
}

export interface RoomDetail {
  room: RoomInfo;
  base_permission_mode?: RoomPermissionMode | null;
  full_access_session?: boolean;
  full_access_eligible_member_ids?: number[];
  members: Member[];
  handoffs: Handoff[];
  permission_mode_limits: PermissionModeMessages;
  permission_mode_notices?: PermissionModeMessages;
  memory_pause?: MemoryPause | null;
}

export interface MemberLabel {
  id: number;
  name: string;
  writes_code: boolean;
}

export interface Member {
  id: number;
  label: string;
  app: string;
  role: string | null;
  status: string;
  observer: boolean;
  launched: boolean;
  model: string | null;
  effort: string | null;
  /** Agent Strix open: the last turn is corrupted by this error; null = normal. */
  wake_error: string | null;
  /** The only one who recorded the room. */
  writer: boolean;
  /** The window has stopped listening because there's been no work for a long time: sleeping, trusted. */
  asleep: boolean;
  /** Playing the role of the Master: the lead speaking to the user, one person per room. */
  master: boolean;
  /** Labels assigned to this member in a label-based room. */
  labels: MemberLabel[];
  /** Activity for the current turn of a Strix-launched agent, when available. */
  activity?: Activity | null;
}

export interface Label {
  id: number;
  name: string;
  builtin: boolean;
  writes_code: boolean;
  instructions: string;
}

export interface NewRoomProvider {
  provider: Provider;
  master: boolean;
  label_ids: number[];
  model: string | null;
  effort: string | null;
}

export interface RoomDefaultProvider {
  provider: Provider;
  enabled: boolean;
  master: boolean;
  label_ids: number[];
  model: string | null;
  effort: string | null;
}

export interface RoomDefaults {
  from_room: { name: string } | null;
  providers: RoomDefaultProvider[];
}

export interface ActivityStep {
  title: string;
  status: "pending" | "in_progress" | "done";
}

/** The time signature is a one-second. */
export interface Activity {
  /** At the start. */
  started_at: number;
  steps: ActivityStep[];
  /** The tool is running; null = agent is thinking. */
  current: { tool: string; detail: string; started_at: number } | null;
  /** A maximum of 20 jobs, old ones. */
  recent: { tool: string; detail: string; seconds: number }[];
}

/** Machine without RAM: The Strix pauses to open up until the free RAM reaches `resume_percent`. */
export interface MemoryPause {
  free_percent: number;
  resume_percent: number;
}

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
}

export interface LibraryRole {
  id: string;
  name: string;
  summary: string;
  instructions: string;
  added: boolean;
}

export interface Role {
  id: number;
  name: string;
  icon: string;
  color: string | null;
  template: string | null;
  instructions: string;
  edited: boolean;
}

/** The role of Master is identified by template, not name. */
export const isMasterRole = (r: Role) => r.template === "master";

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

export interface Handoff {
  id: number;
  from: string | null;
  to_role: string;
  brief: string;
  status: "proposed" | "approved" | "declined";
}

export interface Message {
  id: number;
  kind: "chat" | "event" | "handoff";
  from: string;
  role: string | null;
  body: string;
  reply_to: number | null;
  created_at: number;
  attachments?: Attachment[];
  task_id?: number | null;
}

export type TaskState =
  | "waiting_dep"
  | "queued"
  | "running"
  | "needs_user"
  | "waiting_provider"
  | "done"
  | "blocked"
  | "failed"
  | "cancelled";

export interface TaskView {
  id: number;
  member_id: number;
  provider: Provider;
  label: string;
  title: string;
  brief: string;
  state: TaskState;
  waiting_for: string | null;
  note: string | null;
  run_seconds: number;
  tool_count: number;
  steps: ActivityStep[];
  tools: { tool: string; detail: string; seconds: number }[];
}

export interface PlanView {
  id: number;
  message_id: number | null;
  created_at: number;
  tasks: TaskView[];
}

/** `always_role`: always permitted, but only with the agent holding the role of the requesting agent (only Claude). */
export type PermissionDecision = "once" | "always" | "always_role" | "deny";

/** A proposed rule on the request card (`agy_rule` is the copy to be written for Antigravity). */
export interface PermissionRuleOption {
  rule: string;
  agy_rule: string | null;
}

/**
 * `rule` is a Claude-style rule, each line one (the combination rule)
 * `rules` is the same list, one by one.
 */
export interface PermissionRequest {
  id: number;
  member_id: number;
  from: string;
  role: string | null;
  provider: Provider;
  tool_name: string;
  command: string;
  reason?: string | null;
  rule: string;
  agy_rule: string | null;
  rules: PermissionRuleOption[];
  dangerous: boolean;
  /** Claude is waiting in line: the command without rules is still Allow once. */
  in_turn: boolean;
  /** The rule of thumb is not to separate: only Allow once. */
  once_only: boolean;
  delivery?: "sending" | "failed" | "unconfirmed" | "delivered" | null;
  provider_approval?: boolean;
  /** The rules of the waiting card that the project's Always rule covered: that rule doesn't apply. */
  already_allowed: string[];
  status: "pending" | "approved_once" | "approved_always" | "denied" | "expired";
  note: string | null;
  created_at: number;
  decided_at: number | null;
}

export interface PermissionRule {
  id: number;
  project_id: number;
  provider: Provider;
  rule: string;
  scope: "once" | "always";
  member_id: number | null;
  /** The rule points to one role; null = every agent of the project. */
  role_id: number | null;
  role: string | null;
  preexisting: boolean;
  created_at: number;
}

export interface Attachment {
  id: number;
  message_id: number | null;
  from: string | null;
  path: string;
  name: string;
  mime: string;
  bytes: number;
  note: string | null;
  created_at: number;
  /** Absent when the app is using an older Hub that was already running on the port. */
  sha256?: string;
}

export interface Pr {
  repo: string;
  number: number;
  linked_by: string;
  title: string;
  url: string;
  state: string;
  checks: string;
  failing: string;
  review: string;
  conflict: boolean;
  additions: number;
  deletions: number;
  comments: number;
  checked_at: number | null;
}

export interface EnvMember {
  id: number;
  label: string;
  role: string | null;
  status: string;
  folder: string | null;
  branch: string | null;
  app: string;
}

export interface Env {
  room: string;
  project: string | null;
  folder: string | null;
  /** Project ID (to see the rights rule); missing if Hub has not paid. */
  project_id?: number | null;
  pending_permissions: number;
  git: {
    branch: string | null;
    upstream: string | null;
    ahead: number;
    behind: number;
    dirty: number;
    repo: string | null;
    checked_at: number;
  } | null;
  members: EnvMember[];
  agents: number;
  agents_connected: number;
  context: { used: number; budget: number };
  prs: Pr[];
  canvas_version: number;
  warning?: string | null;
}

export interface CanvasBoard {
  file: string;
  bytes: number;
  modified: number;
  /** The declaration size is <meta name="strix:size" content="1440x1140">; null is the canvas guess by the file name (see Canvas.tsx). */
  width: number | null;
  height: number | null;
}

export interface Canvas {
  version: number;
  pages: { name: string; boards: CanvasBoard[] }[];
}

function call<T>(method: "GET" | "POST" | "DELETE", path: string, body?: unknown): Promise<T> {
  return invoke<T>("api", { method, path, body: body ?? null });
}

const enc = encodeURIComponent;

export const hub = {
  /** Write a redacted UI error to the desktop log (see `lib/uiErrors.ts`). */
  logUiError: (report: UiErrorReport) => invoke<void>("log_ui_error", { ...report }),
  rooms: () => call<RoomInfo[]>("GET", "/rooms"),
  createRoom: (goal: string, folder: string | null, mode: Mode) =>
    call<RoomInfo>("POST", "/rooms", { goal, folder, mode }),
  labels: () => call<Label[]>("GET", "/labels"),
  createLabel: (name: string) => call<Label>("POST", "/labels", { name }),
  roomDefaults: () => call<RoomDefaults>("GET", "/room-defaults"),
  createLabelsRoom: (folder: string, providers: NewRoomProvider[]) =>
    call<RoomInfo>("POST", "/rooms", { folder, providers }),
  launchLabelsAgent: (code: string, provider: Provider, labelIds: number[], model: string | null, effort: string | null) =>
    call<{ id: number }>("POST", `/rooms/${enc(code)}/agents`, { provider, label_ids: labelIds, model, effort }),
  updateMemberLabels: (memberId: number, labelIds: number[], model?: string | null, effort?: string | null) =>
    call("POST", `/members/${memberId}/labels`, {
      label_ids: labelIds,
      ...(model !== undefined ? { model } : {}),
      ...(effort !== undefined ? { effort } : {}),
    }),
  setMaster: (code: string, memberId: number) =>
    call("POST", `/rooms/${enc(code)}/master`, { member_id: memberId }),
  room: (code: string) =>
    call<RoomDetail>("GET", `/rooms/${enc(code)}`),
  setPermissionMode: (
    code: string,
    permissionMode: RoomPermissionMode,
    options?: { confirmFullAccess?: boolean },
  ) =>
    call<{ permission_mode: RoomPermissionMode }>("POST", `/rooms/${enc(code)}/permission-mode`, {
      permission_mode: permissionMode,
      ...(options?.confirmFullAccess ? { confirm_full_access: true } : {}),
    }),
  clearFullAccess: (code: string) =>
    call<{ permission_mode: RoomPermissionMode | null }>("DELETE", `/rooms/${enc(code)}/permission-mode`),
  setPinned: (code: string, pinned: boolean) => call("POST", `/rooms/${enc(code)}/pin`, { pinned }),
  renameRoom: (code: string, name: string) => call<RoomInfo>("POST", `/rooms/${enc(code)}/name`, { name }),
  deleteRoom: (code: string) => call("DELETE", `/rooms/${enc(code)}`),
  messages: (code: string, after: number) =>
    call<Message[]>("GET", `/rooms/${enc(code)}/messages?after=${after}`),
  say: (code: string, text: string, attachmentIds?: number[]) =>
    call<{ id: number }>("POST", `/rooms/${enc(code)}/messages`, { text, attachment_ids: attachmentIds ?? [] }),
  files: (code: string) => call<Attachment[]>("GET", `/rooms/${enc(code)}/files`),
  uploadFile: (code: string, name: string, mime: string, dataBase64: string) =>
    call<Attachment>("POST", `/rooms/${enc(code)}/files`, { name, mime, data_base64: dataBase64 }),
  /** Delete the uploaded but not sent file (leaving the attached chip). */
  deleteFile: (code: string, id: number) => call("DELETE", `/rooms/${enc(code)}/files/${id}`),
  env: (code: string) => call<Env>("GET", `/rooms/${enc(code)}/env`),
  refreshEnv: (code: string) => call<Env>("POST", `/rooms/${enc(code)}/env/refresh`),
  linkPr: (code: string, pr: string) => call<{ linked: string }>("POST", `/rooms/${enc(code)}/prs`, { pr }),
  canvas: (code: string) => call<Canvas>("GET", `/rooms/${enc(code)}/canvas`),
  canvasComment: (code: string, page: string, file: string, text: string, selector?: string) =>
    call<{ id: number }>("POST", `/rooms/${enc(code)}/canvas/comments`, { page, file, text, selector }),
  setRole: (memberId: number, role: string | null) => call("POST", `/members/${memberId}/role`, { role }),
  /** The only one who records the file; null = everyone is recorded. */
  setWriter: (code: string, memberId: number | null) => call("POST", `/rooms/${enc(code)}/writer`, { member_id: memberId }),
  remove: (memberId: number) => call("POST", `/members/${memberId}/remove`),
  decideHandoff: (id: number, approve: boolean) => call("POST", `/handoffs/${id}`, { approve }),
  tasks: (code: string) => call<PlanView[]>("GET", `/rooms/${enc(code)}/tasks`),
  taskAction: (taskId: number, action: "retry" | "cancel" | "done") =>
    call<void>("POST", `/tasks/${taskId}`, { action }),
  permissions: (code: string) => call<PermissionRequest[]>("GET", `/rooms/${enc(code)}/permissions`),
  /** `rule`: rules selected, one line per line; empty = use the proposed rule. */
  decidePermission: (id: number, decision: PermissionDecision, rule?: string, note?: string) =>
    call("POST", `/permissions/${id}`, { decision, rule, note }),
  permissionRules: (projectId: number) => call<PermissionRule[]>("GET", `/projects/${projectId}/permission-rules`),
  revokePermissionRule: (id: number) => call("DELETE", `/permission-rules/${id}`),
  /** Run the provider's CLI through ConPTY/PTY right in the app to log in. */
  startLogin: (provider: Provider, session: number) =>
    invoke<void>("start_login", { provider, session }),
  /** Send the key/copy to the PTY login session running. */
  sendLoginInput: (provider: Provider, input: string) =>
    invoke<void>("send_login_input", { provider, input }),
  /** The PTY log-in session is running. */
  cancelLogin: (provider: Provider) => invoke<void>("cancel_login", { provider }),
  providers: (refresh = false) => call<CliInfo[]>("GET", `/providers${refresh ? "?refresh=1" : ""}`),
  /** The probe is back to a provider. */
  refreshProvider: (provider: Provider) => call<CliInfo>("POST", `/providers/${enc(provider)}/refresh`),
  launchAgent: (code: string, provider: Provider, role: string, model: string | null, effort: string | null) =>
    call<{ id: number }>("POST", `/rooms/${enc(code)}/agents`, { provider, role, model, effort }),
  restart: (memberId: number) => call("POST", `/members/${memberId}/restart`),
  /** The reopening of Agent Strix's old session is now open. */
  resume: (memberId: number) => call<{ ok: boolean }>("POST", `/members/${memberId}/resume`),
  /** Master is at the top of the list. */
  roles: () => call<Role[]>("GET", "/roles").then((rs) => rs.sort((a, b) => Number(isMasterRole(b)) - Number(isMasterRole(a)))),
  createRole: (name: string, instructions: string) => call<{ id: number }>("POST", "/roles", { name, instructions }),
  roleLibrary: () => call<LibraryRole[]>("GET", "/roles/library"),
  addLibraryRole: (id: string) => call<{ id: number }>("POST", "/roles/library", { id }),
  updateRole: (id: number, instructions: string) => call("POST", `/roles/${id}`, { instructions }),
  file: (id: number) =>
    invoke<{ mime: string; text: string | null; data_url: string | null; sha256: string }>("api_file", { path: `/files/${id}` }),
  /** Read files on the machine to see in the app (file chip). Read only, not open with an external program. */
  localFile: (path: string) =>
    invoke<{ path: string; mime: string; text: string | null; data_url: string | null; truncated: boolean }>("read_local_file", { path }),
};

/** URL for the iframe artboard: `strixcanvas` special protocol, carrying the sandbox CSP header. */
export function canvasUrl(code: string, page: string, file: string, version: number): string {
  return `${convertFileSrc(`${code}/${page}/${file}`, "strixcanvas")}?v=${version}`;
}

export function timeOf(ts: number): string {
  return new Date(ts * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

export const ROLE_COLOR: Record<string, string> = {
  Master: "var(--accent)",
  Architect: "var(--arch)",
  Coder: "var(--coder)",
  Reviewer: "var(--rev)",
  Designer: "var(--rev)",
  Tester: "var(--test)",
  Debugger: "var(--test)",
  Security: "var(--rev)",
  DevOps: "var(--arch)",
  Writer: "var(--coder)",
  Researcher: "var(--arch)",
};

export function roleColor(role: string | null | undefined): string {
  return (role && ROLE_COLOR[role]) || "var(--ink-2)";
}

/** Typically type and subtract to filter search for Vietnamese/English labels without distinguishing between regular flowers or signs. */
export function foldText(s: string): string {
  return s
    .normalize("NFD")
    .replace(/\p{Diacritic}/gu, "")
    .replace(/[đĐ]/g, "d")
    .toLowerCase();
}

/** Compare the label name to skip the white space and the usual flowers, matching the `text::same_name` on the Hub side. */
export function sameLabelName(a: string, b: string): boolean {
  const norm = (s: string) => s.replace(/\s+/g, "").toLowerCase();
  return norm(a) === norm(b);
}
