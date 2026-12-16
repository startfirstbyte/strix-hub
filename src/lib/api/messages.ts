import { call, enc } from "./client.ts";
import type { Attachment } from "./files.ts";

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

export const messagesApi = {
  messages: (code: string, after: number) =>
    call<Message[]>("GET", `/rooms/${enc(code)}/messages?after=${after}`),
  say: (code: string, text: string, attachmentIds?: number[]) =>
    call<{ id: number }>("POST", `/rooms/${enc(code)}/messages`, { text, attachment_ids: attachmentIds ?? [] }),
};
