import { memo, type ReactNode } from "react";
import { marked, type MarkedToken, type Token } from "marked";
import { openUrl } from "@tauri-apps/plugin-opener";
import type { Attachment, Member, Message } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import { linkTarget, splitStatus, type FileRef } from "../../../lib/reply";
import { providerMeta } from "./providerMeta";
import TaskFile, { isCanvasPath } from "./TaskFile";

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
    const mb = members.find((m) => m.label !== from && !m.observer && sameName(token, m.label));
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

function renderTalkBody(
  text: string,
  onOpenPath: (f: FileRef) => void,
  onOpenCanvas?: () => void,
): ReactNode[] {
  const rawTokens = marked.lexer(text, { gfm: true, breaks: false });
  const tokens = flattenInlineTokens(rawTokens);
  const out: ReactNode[] = [];
  let charBudget = MAX_TALK_CHARS;

  const pushText = (s: string, key: string, bold = false, code = false) => {
    if (!s || charBudget <= 0) return;
    let piece = s;
    if (piece.length > charBudget) {
      piece = `${piece.slice(0, Math.max(0, charBudget - 1)).trimEnd()}…`;
      charBudget = 0;
    } else {
      charBudget -= piece.length;
    }
    if (code) out.push(<code key={key} className="inline-code">{piece}</code>);
    else if (bold) out.push(<strong key={key}>{piece}</strong>);
    else out.push(<span key={key}>{piece}</span>);
  };

  tokens.forEach((tok, i) => {
    const t = tok as MarkedToken;
    const key = `t${i}`;
    if (t.type === "link" || t.type === "image") {
      const target = linkTarget(t.href);
      const label = t.type === "link" ? t.text : (t.text || t.href);
      if (target.kind === "file") {
        const f = target.file;
        const canCanvas = isCanvasPath(f.path) && !!onOpenCanvas;
        const chipLabel = (
          <>
            {canCanvas ? Icon.canvas(13) : Icon.file(13)}
            <span className="fc-name">{f.name}</span>
            {f.lines && <span className="ln">:{f.lines}</span>}
          </>
        );
        if (canCanvas) {
          out.push(
            <button key={key} type="button" className="file-chip" title={`${f.path}\nOpen Canvas`} onClick={() => onOpenCanvas()}>
              {chipLabel}
            </button>,
          );
        } else if (f.absolute) {
          out.push(
            <button key={key} type="button" className="file-chip" title={`${f.path}${f.lines ? `:${f.lines}` : ""}\nClick to view`} onClick={() => onOpenPath(f)}>
              {chipLabel}
            </button>,
          );
        } else {
          out.push(<span key={key} className="file-chip off" title={f.path}>{chipLabel}</span>);
        }
        return;
      }
      if (target.kind === "url") {
        out.push(
          <button key={key} type="button" className="md-link" title={target.url}
            onClick={() => void openUrl(target.url).catch((e) => console.warn("Could not open link", target.url, e))}>
            {label}
          </button>,
        );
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
const TalkMessage = memo(function TalkMessage({ m, mentionToken, target, colorClass, onOpenFile, onOpenPath, onOpenCanvas }: {
  m: Message;
  mentionToken: string | null;
  target: string | null;
  colorClass: string;
  onOpenFile: (file: Attachment) => void;
  onOpenPath: (file: FileRef) => void;
  onOpenCanvas?: () => void;
}) {
  const body = conciseMessageBody(m, mentionToken);
  return (
    <div className="task-talk-msg">
      <b className={`task-talk-who ${colorClass}`}>
        {target ? `${m.from} → ${target}` : m.from}
      </b>
      <span className="task-talk-body">
        {body ? renderTalkBody(body, onOpenPath, onOpenCanvas) : null}
        {(m.attachments ?? []).map((att) => (
          <TaskFile key={att.id} file={att} onOpenFile={onOpenFile} onOpenCanvas={onOpenCanvas} />
        ))}
      </span>
    </div>
  );
});

export default function TaskTalk({ taskMessages, members, onOpenFile, onOpenPath, onOpenCanvas }: {
  taskMessages: Message[];
  members: Member[];
  onOpenFile: (file: Attachment) => void;
  onOpenPath: (file: FileRef) => void;
  onOpenCanvas?: () => void;
}) {
  if (!taskMessages.length) return null;
  return (
    <div className="task-talk">
      <h2>
        Between providers · {taskMessages.length} {taskMessages.length === 1 ? "message" : "messages"}
      </h2>
      {taskMessages.map((m) => {
        const mention = findMentionedTarget(m.body, m.from, members);
        return (
          <TalkMessage key={m.id} m={m} mentionToken={mention?.token ?? null} target={mention?.target ?? null}
            colorClass={memberColorClass(m.from, members)} onOpenFile={onOpenFile} onOpenPath={onOpenPath}
            onOpenCanvas={onOpenCanvas} />
        );
      })}
    </div>
  );
}
