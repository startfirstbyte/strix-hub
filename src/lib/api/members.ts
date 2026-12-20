import { call, enc } from "./client.ts";
import type { Provider } from "./providers.ts";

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
  current: { tool: string; detail: string; title?: string | null; started_at: number } | null;
  /** A maximum of 20 jobs, old ones. */
  recent: { tool: string; detail: string; title?: string | null; seconds: number }[];
}

export const membersApi = {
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
  setRole: (memberId: number, role: string | null) => call("POST", `/members/${memberId}/role`, { role }),
  /** The only one who records the file; null = everyone is recorded. */
  setWriter: (code: string, memberId: number | null) => call("POST", `/rooms/${enc(code)}/writer`, { member_id: memberId }),
  remove: (memberId: number) => call("POST", `/members/${memberId}/remove`),
  launchAgent: (code: string, provider: Provider, role: string, model: string | null, effort: string | null) =>
    call<{ id: number }>("POST", `/rooms/${enc(code)}/agents`, { provider, role, model, effort }),
  restart: (memberId: number) => call("POST", `/members/${memberId}/restart`),
  /** The reopening of Agent Strix's old session is now open. */
  resume: (memberId: number) => call<{ ok: boolean }>("POST", `/members/${memberId}/resume`),
};
