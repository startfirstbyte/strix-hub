import type { Attachment, Message } from "../../../lib/api";

export type TaskMessages = { chat: Message[]; attachments: Attachment[] };

export function groupTaskMessages(messages: readonly Message[]) {
  const groups = new Map<number, TaskMessages>();
  const seen = new Map<number, Set<number>>();
  for (const message of messages) {
    const id = message.task_id;
    if (id == null) continue;
    const group: TaskMessages = groups.get(id) ?? { chat: [], attachments: [] };
    groups.set(id, group);
    if (message.kind === "chat") group.chat.push(message);
    if (!message.attachments?.length) continue;
    const ids = seen.get(id) ?? new Set<number>();
    seen.set(id, ids);
    for (const file of message.attachments) {
      if (ids.has(file.id)) continue;
      ids.add(file.id);
      group.attachments.push(file);
    }
  }
  return groups;
}
