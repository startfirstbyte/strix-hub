import type { ReactNode } from "react";
import { roleColor, timeOf, type Attachment, type Message, type PermissionRequest, type PlanView } from "../../../lib/api";
import { ProviderBadge } from "../../../lib/icons";
import type { FileRef } from "../../../lib/reply";
import { type buildChatTimeline, PERM_VERB } from "../chatTimeline";
import AgentMessage from "../AgentMessage";
import MessageAttachments, { attachmentsOf } from "./MessageAttachments";

/** The rules of a request, summarized in a line (line of events). */
const rulesText = (p: PermissionRequest) =>
  p.rules.length ? p.rules.map((o) => o.rule).join(", ") : p.rule;

/** The draw command is a short line for the event line; the full version is in the tooltip. */
function shortCommand(cmd: string, max = 64): string {
  const one = cmd.replace(/\s+/g, " ").trim();
  return one.length > max ? `${one.slice(0, max - 1)}…` : one;
}

/** User messages: Hub writes "Friends" for messages that are not sent by members. */
const isMine = (m: Message) => m.kind === "chat" && (m.from === "You" || m.from === "Bạn");

const DELIVERY_LABEL = {
  sending: "Sending approval to Codex",
  failed: "Could not send approval to Codex",
  unconfirmed: "Delivery to Codex unconfirmed",
  delivered: "Approval delivered to Codex",
};

function PermissionEvent({ p }: { p: PermissionRequest }) {
  const rules = rulesText(p);
  return (
    <div className="event" title={rules ? `${p.command}\n\nRules: ${rules}` : p.command}>
      {p.delivery && <span>{DELIVERY_LABEL[p.delivery]} · </span>}
      {PERM_VERB[p.status]} {p.from}: <span className="mono">{shortCommand(p.command)}</span>
    </div>
  );
}

type MessageProps = {
  m: Message;
  files: Attachment[];
  onOpenFile: (file: Attachment) => void;
  onOpenPath: (file: FileRef) => void;
};

function MessageContent({ m, files, onOpenFile, onOpenPath }: MessageProps) {
  if (m.kind === "event") return <div className="event">{m.body}</div>;
  const atts = attachmentsOf(m, files);
  if (isMine(m)) {
    return (
      <div className="me">
        <div className="bubble">
          {m.body.trim() && <div className="msg-body">{m.body}</div>}
          <MessageAttachments items={atts} onOpen={onOpenFile} />
        </div>
        <div className="meta">{timeOf(m.created_at)}</div>
      </div>
    );
  }
  return (
    <AgentMessage body={m.body} timestamp={timeOf(m.created_at)} onOpenFile={onOpenPath} meta={<>
      <ProviderBadge name={m.from} />
      <b style={{ color: roleColor(m.role) }}>{m.role ?? m.from}</b>
      {m.role && <span>{m.from}</span>}
    </>}>
      <MessageAttachments items={atts} onOpen={onOpenFile} />
    </AgentMessage>
  );
}

type TimelineData = ReturnType<typeof buildChatTimeline>;

export default function TimelineItem({ item, plansByMessageId, renderPlan, ...messageProps }: Omit<MessageProps, "m"> & {
  item: TimelineData["items"][number];
  plansByMessageId: TimelineData["plansByMessageId"];
  renderPlan: (plan: PlanView, key: string) => ReactNode;
}) {
  if (item.kind === "perm") return <PermissionEvent p={item.p} />;
  if (item.kind === "plan") return renderPlan(item.plan, item.key);
  return (
    <>
      <MessageContent m={item.m} {...messageProps} />
      {plansByMessageId.get(item.m.id)?.map((plan) => renderPlan(plan, `t${plan.id}`))}
    </>
  );
}
