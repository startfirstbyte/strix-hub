import { useMemo, useState, type ReactNode } from "react";
import type { Tokens } from "marked";
import type { MessageSkill } from "../../lib/api";
import { Icon } from "../../lib/icons";
import { splitStatus, type FileRef, type ReplyStatus } from "../../lib/reply";
import { GraphContext } from "./markdown/CodeBlock";
import { inline, OpenFileContext } from "./markdown/inline";
import { CopyButton, RawToggle } from "./markdown/MessageActions";
import { blocks } from "./MessageMarkdown";
import { messageTokens } from "./messageView";

const STATUS_LABEL: Record<ReplyStatus, string> = {
  done: "Done", ask: "Ask", blocked: "Blocked", plan: "Plan", wip: "WIP",
};

/** Provider reply with Markdown content and actions below the message. */
export default function AgentMessage({ meta, timestamp, body, skills, onOpenFile, onOpenSkill, images, children }: {
  meta: ReactNode;
  timestamp: string;
  body: string;
  /** Skill revisions the agent loaded for this reply. */
  skills?: MessageSkill[];
  /** Click on the chip file: open the viewframe. Otherwise the chip won't click. */
  onOpenFile?: (f: FileRef) => void;
  /** Click on a Used skill tag: open a read-only viewer for that revision and its documents. */
  onOpenSkill?: (skill: MessageSkill) => void;
  /** Pictures, shown under the name line. */
  images?: ReactNode;
  children?: ReactNode;
}) {
  const [raw, setRaw] = useState(false);
  const parsed = useMemo(() => {
    const { status, rest } = splitStatus(body);
    const tokens = messageTokens(rest);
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
      {images}
      <div className="reply-content">
        {hasBody && (raw ? <pre className="mono reply-raw">{body}</pre> : (
          <>
            {parsed.status && (
              <div className={`status-row${parsed.tokens.length ? " has-body" : ""}`}>
                <span className={`badge-status st-${parsed.status}`}>{STATUS_LABEL[parsed.status]}</span>
                {parsed.lead && <div className="lead">{inline(parsed.lead.tokens)}</div>}
              </div>
            )}
            {parsed.tokens.length > 0 && <GraphContext.Provider value={true}><div className="md-reply">{blocks(parsed.tokens)}</div></GraphContext.Provider>}
          </>
        ))}
        {children}
      </div>
      <div className="meta reply-footer">
        {hasBody && (
          <span className="msg-actions">
            <RawToggle raw={raw} onToggle={() => setRaw((value) => !value)} />
            <CopyButton text={body} />
          </span>
        )}
        {skills?.map((skill) => {
          const label = `Used skill: ${skill.name} · Rev ${skill.revision}`;
          const key = `${skill.skill_id}-${skill.revision}`;
          if (onOpenSkill) {
            return (
              <button
                key={key}
                type="button"
                className="skill-used-tag"
                title={label}
                onClick={() => onOpenSkill(skill)}
              >
                {Icon.book(13)}
                <span>{label}</span>
              </button>
            );
          }
          return (
            <span key={key} className="skill-used-tag" title={label}>
              {Icon.book(13)}
              <span>{label}</span>
            </span>
          );
        })}
        <span>{timestamp}</span>
      </div>
    </div>
    </OpenFileContext.Provider>
  );
}
