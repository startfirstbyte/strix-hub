import { memo, type ReactNode } from "react";
import { marked, type MarkedToken, type Token } from "marked";
import { usePreviewPressed } from "../preview/previewItem";
import type { Attachment, Member, Message } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import { linkTarget, splitStatus, type FileRef } from "../../../lib/reply";
import { providerMeta } from "./providerMeta";
import { CanvasChip, CanvasPath, CanvasText, useCanvasTarget } from "../markdown/CanvasLink";
import ExternalLink from "../markdown/ExternalLink";
import TaskFile from "./TaskFile";

const MAX_TALK_CHARS = 240;

function memberColorClass(label: string, members: Member[]): string {
  const mb = members.find((m) => m.label === label);
  return providerMeta(label, mb).colorClass;
}

function sameName(a: string, b: string): boolean {
  const norm = (s: string) => s.replace(/\s+/g, "").toLowerCase();
  return norm(a) === norm(b);
}

/** Find another provider that `@` mentioned in the provider-to-provider message. */
function findMentionedTarget(body: string, from: string, members: Member[]): { target: string; token: string } | null {
  const re = /(?:^|[^\p{L}\p{N}])@([\p{L}\p{N}_-]+)/gu;
  let match: RegExpExecArray | null;
  while ((match = re.exec(body)) !== null) {
    const token = match[1];
    const mb = members.find((m) => m.label !== from && sameName(token, m.label));
    if (mb) return { target: mb.label, token };
    if (!sameName(token, from)) {
      const lower = token.toLowerCase();
      if (lower === "codex") return { target: "Codex", token };
      if (lower === "claude") return { target: "Claude", token };
      if (lower === "antigravity") return { target: "Antigravity", token };
    }
  }
  return null;
}

function flattenInlineTokens(tokens: Token[]): Token[] {
  const out: Token[] = [];
  for (const tok of tokens) {
    if (tok.type === "space") continue;
    if ("tokens" in tok && Array.isArray(tok.tokens) && (tok.type === "paragraph" || tok.type === "heading" || tok.type === "blockquote" || tok.type === "text")) {
      out.push(...flattenInlineTokens(tok.tokens));
      out.push({ type: "text", raw: " ", text: " " } as Token);
    } else if (tok.type === "list") {
      for (const item of (tok as MarkedToken & { items: { tokens: Token[] }[] }).items) {
        out.push(...flattenInlineTokens(item.tokens));
        out.push({ type: "text", raw: " ", text: " " } as Token);
      }
    } else {
      out.push(tok);
    }
  }
  return out;
}

function conciseMessageBody(m: Message, mentionToken: string | null): string {
  let body = m.body.trim();
  if (!body) return "";
  for (const att of m.attachments ?? []) {
    const prefix = `FILE ${att.path}`;
    if (body === prefix) return "";
    if (body.startsWith(`${prefix} `) || body.startsWith(`${prefix}\n`)) {
      body = body.slice(prefix.length).trim();
      break;
    }
  }
  const { rest } = splitStatus(body);
  let text = rest.trim() ? rest.trim() : body;
  if (mentionToken) {
    const leadMention = new RegExp(`^@${mentionToken.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}(?=$|\\s|[:—–\\-])(?:\\s*[:—–\\-]\\s*|\\s+)`, "i");
    const stripped = text.replace(leadMention, "").trim();
    if (stripped) text = stripped;
  }
  return text.replace(/\s+/g, " ").trim();
}

function TalkFileChip({ file, onOpenPath }: { file: FileRef; onOpenPath: (f: FileRef) => void }) {
  const pressed = usePreviewPressed();
  const canvas = useCanvasTarget(file.path);
  if (canvas) return <CanvasChip canvasRef={canvas.ref} path={file.path} onOpen={canvas.open} />;
  const label = (
    <>
      {Icon.file(13)}
      <span className="fc-name">{file.name}</span>
      {file.lines && <span className="ln">:{file.lines}</span>}
    </>
  );
  if (!file.absolute) return <span className="file-chip off" title={file.path}>{label}</span>;
  return (
    <button type="button" aria-pressed={pressed({ kind: "local", file })} className="file-chip" title={`${file.path}${file.lines ? `:${file.lines}` : ""}\nClick to view`}
      onClick={(event) => {
        // WebKit may skip focus on click, and closing the preview returns focus here.
        event.currentTarget.focus();
        onOpenPath(file);
      }}>
      {label}
    </button>
  );
}

function renderTalkBody(text: string, onOpenPath: (f: FileRef) => void): ReactNode[] {
  const rawTokens = marked.lexer(text, { gfm: true, breaks: false });
  const tokens = flattenInlineTokens(rawTokens);
  const out: ReactNode[] = [];
  let charBudget = MAX_TALK_CHARS;

  const pushText = (s: string, key: string, bold = false, code = false) => {
    if (!s || charBudget <= 0) return;
    let piece = s;
    // A cut piece may name a different path than the full text did, so it never becomes a chip.
    let cut = false;
    if (piece.length > charBudget) {
      piece = `${piece.slice(0, Math.max(0, charBudget - 1)).trimEnd()}…`;
      charBudget = 0;
      cut = true;
    } else {
      charBudget -= piece.length;
    }
    if (code) {
      const plain = <code key={key} className="inline-code">{piece}</code>;
      out.push(cut ? plain : <CanvasPath key={key} path={piece} fallback={plain} />);
    } else if (bold) out.push(<strong key={key}>{piece}</strong>);
    else out.push(<span key={key}>{cut ? piece : <CanvasText text={piece} />}</span>);
  };

  tokens.forEach((tok, i) => {
    const t = tok as MarkedToken;
    const key = `t${i}`;
    if (t.type === "link" || t.type === "image") {
      const target = linkTarget(t.href);
      const label = t.type === "link" ? t.text : (t.text || t.href);
      if (target.kind === "file") {
        out.push(<TalkFileChip key={key} file={target.file} onOpenPath={onOpenPath} />);
        return;
      }
      if (target.kind === "url") {
        out.push(<ExternalLink key={key} url={target.url}>{label}</ExternalLink>);
        return;
      }
      pushText(label, key);
      return;
    }
    if (t.type === "codespan") {
      pushText(t.text, key, false, true);
      return;
    }
    if (t.type === "strong") {
      pushText(t.text, key, true, false);
      return;
    }
    if (t.type === "em" || t.type === "del" || t.type === "text" || t.type === "escape") {
      pushText(t.text, key);
      return;
    }
    if ("raw" in tok && typeof tok.raw === "string") {
      pushText(tok.raw.replace(/\s+/g, " "), key);
    }
  });
  return out;
}

/**
 * Memoized because task and member updates re-render the task rows. Member data arrives as strings, so a
 * rename or a new color still renders. The callbacks must be stable.
 */
const TalkMessage = memo(function TalkMessage({ m, mentionToken, target, colorClass, onOpenFile, onOpenPath }: {
  m: Message;
  mentionToken: string | null;
  target: string | null;
  colorClass: string;
  onOpenFile: (file: Attachment) => void;
  onOpenPath: (file: FileRef) => void;
}) {
  const body = conciseMessageBody(m, mentionToken);
  return (
    <div className="task-talk-msg">
      <b className={`task-talk-who ${colorClass}`}>
        {target ? `${m.from} → ${target}` : m.from}
      </b>
      <span className="task-talk-body">
        {body ? renderTalkBody(body, onOpenPath) : null}
        {(m.attachments ?? []).map((att) => (
          <TaskFile key={att.id} file={att} onOpenFile={onOpenFile} />
        ))}
      </span>
    </div>
  );
});

export default function TaskTalk({ taskMessages, members, onOpenFile, onOpenPath }: {
  taskMessages: Message[];
  members: Member[];
  onOpenFile: (file: Attachment) => void;
  onOpenPath: (file: FileRef) => void;
}) {
  if (!taskMessages.length) return null;
  return (
    <div className="task-talk">
      <h2>
        Messages · {taskMessages.length} {taskMessages.length === 1 ? "message" : "messages"}
      </h2>
      {taskMessages.map((m) => {
        const mention = findMentionedTarget(m.body, m.from, members);
        return (
          <TalkMessage key={m.id} m={m} mentionToken={mention?.token ?? null} target={mention?.target ?? null}
            colorClass={memberColorClass(m.from, members)} onOpenFile={onOpenFile} onOpenPath={onOpenPath} />
        );
      })}
    </div>
  );
}
