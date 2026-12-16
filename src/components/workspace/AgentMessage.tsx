import { useMemo, useState, type ReactNode } from "react";
import { marked, type Tokens } from "marked";
import { splitStatus, type FileRef, type ReplyStatus } from "../../lib/reply";
import { blocks, CopyButton, inline, OpenFileContext } from "./MessageMarkdown";

const STATUS_LABEL: Record<ReplyStatus, string> = {
  done: "Done", ask: "Ask", blocked: "Blocked", plan: "Plan", wip: "WIP",
};

/** Provider reply with Markdown content and actions below the message. */
export default function AgentMessage({ meta, timestamp, body, onOpenFile, children }: {
  meta: ReactNode;
  timestamp: string;
  body: string;
  /** Click on the chip file: open the viewframe. Otherwise the chip won't click. */
  onOpenFile?: (f: FileRef) => void;
  children?: ReactNode;
}) {
  const [raw, setRaw] = useState(false);
  const parsed = useMemo(() => {
    const { status, rest } = splitStatus(body);
    const tokens = marked.lexer(rest, { gfm: true, breaks: true }).filter((t) => t.type !== "space");
    // The first paragraph is the quotation next to the badge.
    const lead = status && tokens[0]?.type === "paragraph" ? (tokens.shift() as Tokens.Paragraph) : null;
    return { status, lead, tokens };
  }, [body]);
  const hasBody = body.trim().length > 0;

  return (
    <OpenFileContext.Provider value={onOpenFile ?? null}>
    <div className="them">
      <div className="meta">
        {meta}
      </div>
      <div className="reply-content">
        {hasBody && (raw ? <pre className="mono reply-raw">{body}</pre> : (
          <>
            {parsed.status && (
              <div className={`status-row${parsed.tokens.length ? " has-body" : ""}`}>
                <span className={`badge-status st-${parsed.status}`}>{STATUS_LABEL[parsed.status]}</span>
                {parsed.lead && <div className="lead">{inline(parsed.lead.tokens)}</div>}
              </div>
            )}
            {parsed.tokens.length > 0 && <div className="md-reply">{blocks(parsed.tokens)}</div>}
          </>
        ))}
        {children}
      </div>
      <div className="meta reply-footer">
        {hasBody && (
          <span className="msg-actions">
            <button className="mini-act" aria-pressed={raw} title={raw ? "Show formatted reply" : "Show raw text"}
              onClick={() => setRaw((r) => !r)}>
              {raw ? "Formatted" : "Raw"}
            </button>
            <CopyButton text={body} />
          </span>
        )}
        <span>{timestamp}</span>
      </div>
    </div>
    </OpenFileContext.Provider>
  );
}
