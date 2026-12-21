import { call, enc } from "./client.ts";
import type { Attachment } from "./files.ts";

/** A skill revision an agent loaded for one reply. */
export interface MessageSkill {
  skill_id: number;
  revision: number;
  name: string;
  /** Reference document names the agent received in that turn; absent when none were delivered. */
  documents?: string[];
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
  /** Skill revisions the agent loaded for this reply; absent when it used none. */
  skills?: MessageSkill[];
}

export const messagesApi = {
  messages: (code: string, after: number) =>
    call<Message[]>("GET", `/rooms/${enc(code)}/messages?after=${after}`),
  say: (code: string, text: string, attachmentIds?: number[]) =>
    call<{ id: number }>("POST", `/rooms/${enc(code)}/messages`, { text, attachment_ids: attachmentIds ?? [] }),
};
