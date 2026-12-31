import { memo, type ReactNode } from "react";
import { MCP_TOOL, SKILL_EDIT_TOOL, timeOf, type Attachment, type Message, type MessageSkill, type PermissionRequest, type PlanView } from "../../../lib/api";
import { ProviderBadge } from "../../../lib/icons";
import type { FileRef } from "../../../lib/reply";
import { type buildChatTimeline, PERM_VERB } from "../chatTimeline";
import UserMessage from "../UserMessage";
import AgentMessage from "../AgentMessage";
import { CopyButton } from "../markdown/MessageActions";
import MessageAttachments, { attachmentsOf, splitAttachments } from "./MessageAttachments";
import MessageImages from "./MessageImages";

/** The rules of a request, summarized in a line (line of events). */
const rulesText = (p: PermissionRequest) =>
  p.rules.length ? p.rules.map((o) => o.rule).join(", ") : p.rule;

/** Cards whose first line says what they do; the rest stays in the tooltip. */
const FIRST_LINE_TOOLS = [MCP_TOOL, SKILL_EDIT_TOOL];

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
  const line = FIRST_LINE_TOOLS.includes(p.tool_name) ? p.command.split("\n", 1)[0] : p.command;
  return (
    <div className="event" title={rules ? `${p.command}\n\nRules: ${rules}` : p.command}>
      {p.delivery && <span>{DELIVERY_LABEL[p.delivery]} · </span>}
      {PERM_VERB[p.status]} {p.from}: <span className="mono">{shortCommand(line)}</span>
    </div>
  );
}

type MessageProps = {
  m: Message;
  files: Attachment[];
  onOpenFile: (file: Attachment) => void;
  onOpenPath: (file: FileRef) => void;
  onOpenSkill?: (skill: MessageSkill) => void;
};

/** Attachments are compared field by field, so a reloaded file list re-renders only the messages it changes. */
function sameAttachments(a: Attachment[], b: Attachment[]): boolean {
  return a.length === b.length && a.every((file, i) => {
    const other = b[i];
    return file === other || (Object.keys({ ...file, ...other }) as (keyof Attachment)[])
      .every((key) => file[key] === other[key]);
  });
}

function sameMessage(a: MessageProps, b: MessageProps): boolean {
  return a.m === b.m && a.onOpenFile === b.onOpenFile && a.onOpenPath === b.onOpenPath
    && a.onOpenSkill === b.onOpenSkill
    && (a.files === b.files || sameAttachments(attachmentsOf(a.m, a.files), attachmentsOf(b.m, b.files)));
}

/**
 * Memoized because the timeline renders on every room, task and permission update. `m` keeps its identity
 * between polls, and the callbacks must be stable.
 */
const MessageContent = memo(function MessageContent({ m, files, onOpenFile, onOpenPath, onOpenSkill }: MessageProps) {
  if (m.kind === "event") return <div className="event">{m.body}</div>;
  const attached = splitAttachments(attachmentsOf(m, files));
  const images = <MessageImages images={attached.images} onOpen={onOpenFile} />;
  const cards = attached.files.length > 0 && <MessageAttachments items={attached.files} onOpen={onOpenFile} />;
  if (isMine(m)) {
    return (
      <UserMessage body={m.body} timestamp={timeOf(m.created_at)} onOpenFile={onOpenPath} images={images}>
        {cards}
      </UserMessage>
    );
  }
  return (
    <AgentMessage body={m.body} timestamp={timeOf(m.created_at)} skills={m.skills} onOpenFile={onOpenPath} onOpenSkill={onOpenSkill} images={images} meta={<>
      <ProviderBadge name={m.from} />
      <b>{m.from}</b>
    </>}>
      {cards}
    </AgentMessage>
  );
}, sameMessage);

type TimelineData = ReturnType<typeof buildChatTimeline>;

export default function TimelineItem({ item, plansByMessageId, messagesById, renderPlan, ...messageProps }: Omit<MessageProps, "m"> & {
  item: TimelineData["items"][number];
  messagesById: ReadonlyMap<number, Message>;
  plansByMessageId: TimelineData["plansByMessageId"];
  renderPlan: (plan: PlanView, key: string) => ReactNode;
}) {
  if (item.kind === "perm") return <PermissionEvent p={item.p} />;
  if (item.kind === "plan") return renderPlan(item.plan, item.key);
  const message = item.m;
  if (message.kind === "event" && message.reply_to !== null) {
    const request = messagesById.get(message.reply_to);
    return (
      <div className="event request-event">
        <span>Request #{message.reply_to} · {message.body}</span>
        {request?.body.trim() && <CopyButton text={request.body} idleLabel="Copy request" />}
        {request && attachmentsOf(request, messageProps.files).length > 0 && (
          <span>Attach any files again when sending a new message.</span>
        )}
      </div>
    );
  }
  return (
    <>
      <MessageContent m={item.m} {...messageProps} />
      {plansByMessageId.get(item.m.id)?.map((plan) => renderPlan(plan, `t${plan.id}`))}
    </>
  );
}
