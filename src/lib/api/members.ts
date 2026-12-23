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
  status: string;
  launched: boolean;
  model: string | null;
  effort: string | null;
  /** Agent Strix open: the last turn is corrupted by this error; null = normal. */
  wake_error: string | null;
  /** Holds a label that writes code: the only kind of agent that edits project files. */
  writer: boolean;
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
  remove: (memberId: number) => call("POST", `/members/${memberId}/remove`),
  restart: (memberId: number) => call("POST", `/members/${memberId}/restart`),
  /** The reopening of Agent Strix's old session is now open. */
  resume: (memberId: number) => call<{ ok: boolean }>("POST", `/members/${memberId}/resume`),
  /** Answer a queued message now, in a read-only run beside the member's turns. */
  sendNow: (memberId: number, messageId: number) =>
    call<{ ok: boolean }>("POST", `/members/${memberId}/answer`, { message_id: messageId }),
};
