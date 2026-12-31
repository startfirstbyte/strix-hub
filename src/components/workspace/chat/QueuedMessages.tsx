import { useState } from "react";
import type { Attachment, Message, QueuedRequest } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import type { FileRef } from "../../../lib/reply";
import UserMessage from "../UserMessage";
import MessageAttachments, { attachmentsOf, splitAttachments } from "./MessageAttachments";
import MessageImages from "./MessageImages";
import { queuedStatus } from "./queueStatus";

function SendNow({ request, onSendNow }: {
  request: QueuedRequest;
  onSendNow: (request: QueuedRequest) => Promise<void>;
}) {
  const [sending, setSending] = useState(false);
  if (request.answering) return <button type="button" className="btn" disabled>Answering…</button>;
  if (!request.send_now) return null;
  return (
    <button type="button" className="btn" disabled={sending} aria-label={`Send now to ${request.label}`}
      title="Get a read-only answer now. Work that changes files still waits."
      onClick={() => {
        setSending(true);
        void onSendNow(request).finally(() => setSending(false));
      }}>
      Send now
    </button>
  );
}

export default function QueuedMessages({ groups, messages, files, onOpenFile, onOpenPath, onSendNow, onOpenWorktree }: {
  groups: ReadonlyMap<number, QueuedRequest[]>;
  messages: ReadonlyMap<number, Message>;
  files: Attachment[];
  onOpenFile: (file: Attachment) => void;
  onOpenPath: (file: FileRef) => void;
  onSendNow: (request: QueuedRequest) => Promise<void>;
  /** Present when the project folder can have a worktree and this room has none. */
  onOpenWorktree?: () => void;
}) {
  if (!groups.size) return null;
  return (
    <section className="queued-messages" aria-label="Queued messages" tabIndex={0}>
      <div className="queued-message-list" aria-live="polite">
        {[...groups].map(([id, requests]) => {
          const message = messages.get(id);
          const blocked = requests.some((request) => request.reason === "busy" && request.blocked_room);
          const attached = splitAttachments(message ? attachmentsOf(message, files) : []);
          return (
            <UserMessage key={id} body={message?.body ?? (requests[0].preview || "Attachment")}
              onOpenFile={onOpenPath} images={<MessageImages images={attached.images} onOpen={onOpenFile} />} status={<>
                {requests.map((request) => (
                  <span className="queued-message-status" key={request.member_id}>
                    {Icon.clock(13)}{queuedStatus(request)}
                    <SendNow request={request} onSendNow={onSendNow} />
                  </span>
                ))}
                {onOpenWorktree && blocked && (
                  <span className="queued-message-status">
                    <button type="button" className="btn" onClick={onOpenWorktree}>Open a room in a new worktree</button>
                  </span>
                )}
              </>}>
              {attached.files.length > 0 && <MessageAttachments items={attached.files} onOpen={onOpenFile} />}
            </UserMessage>
          );
        })}
      </div>
    </section>
  );
}
