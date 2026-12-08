// Gọi Hub qua lệnh Tauri `api` (Hub từ chối request trực tiếp từ webview).
import { invoke, convertFileSrc } from "@tauri-apps/api/core";

export type Mode = "review" | "auto";

export interface RoomInfo {
  id: number;
  code: string;
  name: string;
  goal: string;
  mode: Mode;
  project: string | null;
  folder: string | null;
  invite_url: string;
  invite_text: string;
  /** Số yêu cầu quyền đang chờ người dùng duyệt. */
  pending_permissions: number;
  /** Id dự án của phòng (để xem quy tắc quyền); thiếu nếu Hub chưa trả. */
  project_id?: number | null;
  /** Người dùng đã ghim phòng lên đầu menu trái. */
  pinned: boolean;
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
  /** Agent Strix mở: lượt gần nhất hỏng vì lỗi này; null = bình thường. */
  wake_error: string | null;
  /** Người duy nhất được ghi file của phòng. */
  writer: boolean;
  /** Phiên cửa sổ đã ngừng nghe vì lâu không có việc: đang ngủ, tin được giữ. */
  asleep: boolean;
}

/** Máy thiếu RAM: Strix tạm dừng mở lượt mới tới khi RAM trống đạt `resume_percent`. */
export interface MemoryPause {
  free_percent: number;
  resume_percent: number;
}

export type Provider = "claude" | "antigravity";

export interface CliInfo {
  provider: Provider;
  path: string | null;
  version: string | null;
  models: string[];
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

export const EFFORTS: Record<Provider, { id: string; label: string }[]> = {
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
}

/** `always_role`: luôn cho phép, nhưng chỉ với agent đang giữ vai của agent xin quyền (chỉ Claude). */
export type PermissionDecision = "once" | "always" | "always_role" | "deny";

/** Một quy tắc đề xuất trên thẻ xin quyền (`agy_rule` là bản sẽ ghi cho Antigravity). */
export interface PermissionRuleOption {
  rule: string;
  agy_rule: string | null;
}

/**
 * Yêu cầu cấp quyền của agent. `rule` là các quy tắc kiểu Claude, mỗi dòng một cái (lệnh ghép
 * được tách thành nhiều đoạn); `rules` là cùng danh sách đó, từng cái một.
 */
export interface PermissionRequest {
  id: number;
  member_id: number;
  from: string;
  role: string | null;
  provider: Provider;
  tool_name: string;
  command: string;
  rule: string;
  agy_rule: string | null;
  rules: PermissionRuleOption[];
  dangerous: boolean;
  /** Quy tắc khớp nguyên văn lệnh ghép không tách được: chỉ Allow once. */
  once_only: boolean;
  /** Quy tắc của thẻ đang chờ mà quy tắc Always của dự án đã bao phủ: quy tắc đó không có hiệu lực. */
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
  /** Quy tắc chỉ cho một vai; null = mọi agent của dự án. */
  role_id: number | null;
  role: string | null;
  preexisting: boolean;
  created_at: number;
}

export interface Digest {
  id: number;
  kind: "digest" | "answer";
  question: string | null;
  body: string;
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
  /** Id dự án (để xem quy tắc quyền); thiếu nếu Hub chưa trả. */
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
  secretary: boolean;
  memory_items: number;
  context: { used: number; budget: number };
  prs: Pr[];
  canvas_version: number;
  warning?: string | null;
}

export interface CanvasBoard {
  file: string;
  bytes: number;
  modified: number;
  /** Cỡ khai báo bằng <meta name="strix:size" content="1440x1140">; null thì canvas đoán theo tên file (xem Canvas.tsx). */
  width: number | null;
  height: number | null;
}

export interface Canvas {
  version: number;
  pages: { name: string; boards: CanvasBoard[] }[];
}

export interface Memo {
  notes: { id: number; kind: string; text: string; resolved: boolean; created_at: number; by: string | null }[];
  memory: { id: number; kind: string; text: string; status: string; created_at: number; room: string | null }[];
}

export interface SetupInfo {
  mcp_url: string;
  claude_command: string;
  antigravity_command: string;
  antigravity_json: string;
  data_dir: string;
}

function call<T>(method: "GET" | "POST" | "DELETE", path: string, body?: unknown): Promise<T> {
  return invoke<T>("api", { method, path, body: body ?? null });
}

const enc = encodeURIComponent;

export const hub = {
  rooms: () => call<RoomInfo[]>("GET", "/rooms"),
  createRoom: (goal: string, folder: string | null, mode: Mode) =>
    call<RoomInfo>("POST", "/rooms", { goal, folder, mode }),
  room: (code: string) =>
    call<{ room: RoomInfo; members: Member[]; handoffs: Handoff[]; memory_pause?: MemoryPause | null }>("GET", `/rooms/${enc(code)}`),
  setPinned: (code: string, pinned: boolean) => call("POST", `/rooms/${enc(code)}/pin`, { pinned }),
  messages: (code: string, after: number) =>
    call<Message[]>("GET", `/rooms/${enc(code)}/messages?after=${after}`),
  say: (code: string, text: string) =>
    call<{ to: "ask" | "post"; id: number }>("POST", `/rooms/${enc(code)}/messages`, { text }),
  digests: (code: string) => call<Digest[]>("GET", `/rooms/${enc(code)}/digests`),
  memo: (code: string) => call<Memo>("GET", `/rooms/${enc(code)}/memo`),
  files: (code: string) => call<Attachment[]>("GET", `/rooms/${enc(code)}/files`),
  env: (code: string) => call<Env>("GET", `/rooms/${enc(code)}/env`),
  refreshEnv: (code: string) => call<Env>("POST", `/rooms/${enc(code)}/env/refresh`),
  linkPr: (code: string, pr: string) => call<{ linked: string }>("POST", `/rooms/${enc(code)}/prs`, { pr }),
  setSecretary: (code: string, on: boolean) => call("POST", `/rooms/${enc(code)}/secretary`, { on }),
  canvas: (code: string) => call<Canvas>("GET", `/rooms/${enc(code)}/canvas`),
  canvasComment: (code: string, page: string, file: string, text: string, selector?: string) =>
    call<{ id: number }>("POST", `/rooms/${enc(code)}/canvas/comments`, { page, file, text, selector }),
  setRole: (memberId: number, role: string | null) => call("POST", `/members/${memberId}/role`, { role }),
  /** Người duy nhất được ghi file; null = ai cũng được ghi. */
  setWriter: (code: string, memberId: number | null) => call("POST", `/rooms/${enc(code)}/writer`, { member_id: memberId }),
  remove: (memberId: number) => call("POST", `/members/${memberId}/remove`),
  replace: (memberId: number) => call<{ invite_text: string }>("POST", `/members/${memberId}/replace`),
  decideHandoff: (id: number, approve: boolean) => call("POST", `/handoffs/${id}`, { approve }),
  decideMemory: (id: number, approve: boolean) => call("POST", `/memory/${id}`, { approve }),
  permissions: (code: string) => call<PermissionRequest[]>("GET", `/rooms/${enc(code)}/permissions`),
  /** `rule`: các quy tắc đã chọn, mỗi dòng một cái; bỏ trống = dùng quy tắc đề xuất. */
  decidePermission: (id: number, decision: PermissionDecision, rule?: string, note?: string) =>
    call("POST", `/permissions/${id}`, { decision, rule, note }),
  permissionRules: (projectId: number) => call<PermissionRule[]>("GET", `/projects/${projectId}/permission-rules`),
  revokePermissionRule: (id: number) => call("DELETE", `/permission-rules/${id}`),
  setup: () => invoke<SetupInfo>("setup_info"),
  /** Chạy `claude mcp add` (người dùng bấm nút); lệnh Tauri riêng, không qua `/api`. */
  connectClaudeCode: () => invoke<void>("connect_claude_code"),
  providers: () => call<CliInfo[]>("GET", "/providers"),
  launchAgent: (code: string, provider: Provider, role: string, model: string | null, effort: string | null) =>
    call<{ id: number }>("POST", `/rooms/${enc(code)}/agents`, { provider, role, model, effort }),
  restart: (memberId: number) => call("POST", `/members/${memberId}/restart`),
  /** Mở lại phiên cũ; agent nối từ cửa sổ nhận `rejoin_text` để dán vào cửa sổ. */
  resume: (memberId: number) => call<{ rejoin_text: string | null }>("POST", `/members/${memberId}/resume`),
  roles: () => call<Role[]>("GET", "/roles"),
  createRole: (name: string, instructions: string) => call<{ id: number }>("POST", "/roles", { name, instructions }),
  roleLibrary: () => call<LibraryRole[]>("GET", "/roles/library"),
  addLibraryRole: (id: string) => call<{ id: number }>("POST", "/roles/library", { id }),
  updateRole: (id: number, instructions: string) => call("POST", `/roles/${id}`, { instructions }),
  file: (id: number) =>
    invoke<{ mime: string; text: string | null; data_url: string | null }>("api_file", { path: `/files/${id}` }),
};

/** URL cho iframe artboard: giao thức riêng `strixcanvas`, mang header CSP sandbox. */
export function canvasUrl(code: string, page: string, file: string, version: number): string {
  return `${convertFileSrc(`${code}/${page}/${file}`, "strixcanvas")}?v=${version}`;
}

export function timeOf(ts: number): string {
  return new Date(ts * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

export const ROLE_COLOR: Record<string, string> = {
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
