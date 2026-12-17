import type { Attachment, Message, QueuedRequest } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import type { FileRef } from "../../../lib/reply";
import UserMessage from "../UserMessage";
import MessageAttachments, { attachmentsOf } from "./MessageAttachments";
import { queuedStatus } from "./queueStatus";

export default function QueuedMessages({ groups, messages, files, onOpenFile, onOpenPath }: {
  groups: ReadonlyMap<number, QueuedRequest[]>;
  messages: ReadonlyMap<number, Message>;
  files: Attachment[];
  onOpenFile: (file: Attachment) => void;
  onOpenPath: (file: FileRef) => void;
}) {
  if (!groups.size) return null;
  return (
    <section className="queued-messages" aria-label="Queued messages" tabIndex={0}>
      <div className="queued-message-list" aria-live="polite">
        {[...groups].map(([id, requests]) => {
          const message = messages.get(id);
          return (
            <UserMessage key={id} body={message?.body ?? (requests[0].preview || "Attachment")}
              onOpenFile={onOpenPath} status={
                requests.map((request) => (
                  <span className="queued-message-status" key={request.member_id}>
                    {Icon.clock(13)}{queuedStatus(request)}
                  </span>
                ))
              }>
              {message && <MessageAttachments items={attachmentsOf(message, files)} onOpen={onOpenFile} />}
            </UserMessage>
          );
        })}
      </div>
    </section>
  );
}
