import { useEffect, useMemo, useState, type KeyboardEvent, type ReactNode } from "react";
import { marked, type MarkedToken, type Token } from "marked";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  type ActivityStep,
  type Attachment,
  type Member,
  type Message,
  type PlanView,
  type TaskView,
} from "../../lib/api";
import { Icon } from "../../lib/icons";
import { groupRuns, shortDetail } from "../../lib/activity";
import { linkTarget, splitStatus, type FileRef } from "../../lib/reply";

export interface TaskBlockProps {
  plan: PlanView;
  members: Member[];
  messages: Message[];
  compact?: boolean;
  onAction: (taskId: number, action: "retry" | "cancel" | "done") => Promise<void>;
  onOpenFile: (a: Attachment) => void;
  onOpenPath: (f: FileRef) => void;
  onOpenCanvas?: () => void;
}

type TaskAction = "retry" | "cancel" | "done";

const MAX_TALK_CHARS = 240;

const STEP_ICON: Record<ActivityStep["status"], () => ReactNode> = {
  pending: () => Icon.dashCircle(15),
  in_progress: () => Icon.spinner(15),
  done: () => Icon.check(15),
};

const STEP_CLASS: Record<ActivityStep["status"], string> = {
  pending: "st-wait",
  in_progress: "st-run",
  done: "st-done",
};

function duration(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  if (s < 60) return `${s}s`;
  const two = (n: number) => String(n).padStart(2, "0");
  if (s < 3600) return `${Math.floor(s / 60)}m ${two(s % 60)}s`;
  return `${Math.floor(s / 3600)}h ${two(Math.floor((s % 3600) / 60))}m`;
}

const nowSeconds = () => Math.floor(Date.now() / 1000);

function Elapsed({ since, className = "num muted" }: { since: number; className?: string }) {
  const [now, setNow] = useState(nowSeconds);
  useEffect(() => {
    const t = window.setInterval(() => setNow(nowSeconds()), 500);
    return () => window.clearInterval(t);
  }, []);
  return <span className={className}>{duration(now - since)}</span>;
}

function providerMeta(provider: string, member?: Member): { name: string; colorClass: string } {
  const norm = provider.trim().toLowerCase();
  if (norm === "claude" || norm === "claude_code") {
    return { name: "Claude", colorClass: "c-claude" };
  }
  if (norm === "codex" || member?.app === "codex") return { name: "Codex", colorClass: "c-codex" };
  if (norm === "antigravity") {
    return { name: "Antigravity", colorClass: "c-agy" };
  }
  if (member?.app === "claude_code") {
    return { name: provider || "Claude", colorClass: "c-claude" };
  }
  if (member?.app === "antigravity") {
    return { name: provider || "Antigravity", colorClass: "c-agy" };
  }
  return { name: provider, colorClass: "" };
}

function memberColorClass(label: string, members: Member[]): string {
  const mb = members.find((m) => m.label === label);
  return providerMeta(label, mb).colorClass;
}

function isCanvasPath(path: string): boolean {
  const p = path.replace(/\\/g, "/");
  return p.startsWith(".strix/canvas/") || p.startsWith("/.strix/canvas/");
}

/** Press the Space/Enter button on the inner child. `<summary>` Turn it on/off. `<details>`. */
function stopSummaryKey(e: KeyboardEvent<HTMLButtonElement>) {
  if (e.key === " " || e.key === "Enter") {
    e.stopPropagation();
  }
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

function attachmentsForTask(taskId: number, messages: Message[]): Attachment[] {
  const seen = new Set<number>();
  const out: Attachment[] = [];
  for (const m of messages) {
    if (m.task_id !== taskId) continue;
    for (const att of m.attachments ?? []) {
      if (!seen.has(att.id)) {
        seen.add(att.id);
        out.push(att);
      }
    }
  }
  return out;
}

function TaskRow({
  task,
  member,
  members,
  messages,
  compact,
  onAction,
  onOpenFile,
  onOpenPath,
  onOpenCanvas,
}: {
  task: TaskView;
  member?: Member;
  members: Member[];
  messages: Message[];
  compact?: boolean;
  onAction: (taskId: number, action: TaskAction) => Promise<void>;
  onOpenFile: (a: Attachment) => void;
  onOpenPath: (f: FileRef) => void;
  onOpenCanvas?: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);

  const prov = providerMeta(task.provider, member);
  const taskMessages = useMemo(
    () => messages.filter((m) => m.task_id === task.id && m.kind === "chat"),
    [messages, task.id],
  );
  const taskAttachments = useMemo(
    () => attachmentsForTask(task.id, messages),
    [messages, task.id],
  );

  async function run(action: TaskAction) {
    setBusy(true);
    setActionError(null);
    try {
      await onAction(task.id, action);
    } catch (e) {
      setActionError(String(e));
    } finally {
      setBusy(false);
    }
  }

  function openAttachment(att: Attachment) {
    if (isCanvasPath(att.path) && onOpenCanvas) {
      onOpenCanvas();
    } else {
      onOpenFile(att);
    }
  }

  const state: string = task.state;
  const isErrorState = state === "failed" || state === "blocked";
  const isMutedTitle = state === "waiting_dep" || state === "cancelled";
  const isTerminal = state === "done" || state === "cancelled";

  let statusIcon: ReactNode;
  let statusIconClass: string;
  let statusClass = "task-status";
  let statusContent: ReactNode;

  switch (state) {
    case "done":
      statusIcon = Icon.okCircle(16);
      statusIconClass = "st-done";
      statusClass = "task-status num";
      statusContent = task.run_seconds > 0 ? `Done · ${duration(task.run_seconds)}` : "Done";
      break;
    case "running": {
      statusIcon = Icon.spinner(16);
      statusIconClass = "st-run";
      statusClass = "task-status live";
      const act = member?.activity;
      const cur = act?.current;
      const since = cur?.started_at ?? act?.started_at;
      if (cur) {
        statusContent = (
          <>
            <span>Running {cur.tool}</span>
            {cur.detail && <span className="mono" title={cur.detail}>{shortDetail(cur.detail)}</span>}
            {since !== undefined && <Elapsed key={since} since={since} />}
          </>
        );
      } else if (act) {
        statusContent = (
          <>
            <span>Thinking…</span>
            {since !== undefined && <Elapsed key={since} since={since} />}
          </>
        );
      } else {
        statusContent = "Running";
      }
      break;
    }
    case "queued":
    case "todo":
      statusIcon = Icon.dashCircle(16);
      statusIconClass = "st-wait";
      statusContent = "Queued";
      break;
    case "waiting_dep":
      statusIcon = Icon.dashCircle(16);
      statusIconClass = "st-wait";
      statusContent = task.waiting_for ? `Waiting for ${task.waiting_for.toLowerCase()}` : "Waiting";
      break;
    case "needs_user":
      statusIcon = Icon.hand(16);
      statusIconClass = "st-ask";
      statusClass = "task-status ask";
      statusContent = "Waiting for your OK";
      break;
    case "waiting_provider":
      statusIcon = Icon.dashCircle(16);
      statusIconClass = "st-wait";
      statusContent = task.waiting_for ? `Waiting for ${task.waiting_for}` : "Waiting for provider";
      break;
    case "blocked":
      statusIcon = Icon.hand(16);
      statusIconClass = "st-err";
      statusClass = "task-status err";
      statusContent = "Blocked";
      break;
    case "failed":
      statusIcon = Icon.xCircle(16);
      statusIconClass = "st-err";
      statusClass = "task-status err";
      statusContent = "Failed";
      break;
    case "cancelled":
    default:
      statusIcon = Icon.minus(16);
      statusIconClass = "st-wait";
      statusContent = "Cancelled";
      break;
  }

  const fileChips = state === "done" && taskAttachments.length > 0 && taskAttachments.map((att) => (
    <button
      key={att.id}
      type="button"
      className="task-file"
      title={isCanvasPath(att.path) && onOpenCanvas ? `${att.path}\nOpen Canvas` : att.path}
      onClick={(e) => {
        e.preventDefault();
        e.stopPropagation();
        openAttachment(att);
      }}
      onKeyDown={stopSummaryKey}
      onKeyUp={stopSummaryKey}
    >
      {isCanvasPath(att.path) ? Icon.canvas(14) : att.mime.startsWith("image/") ? Icon.image(14) : Icon.file(14)}
      <span className="cut">{att.name}</span>
    </button>
  ));

  const quickRetry = isErrorState && (
    <button
      type="button"
      className="task-retry"
      disabled={busy}
      onClick={(e) => {
        e.preventDefault();
        e.stopPropagation();
        void run("retry");
      }}
      onKeyDown={stopSummaryKey}
      onKeyUp={stopSummaryKey}
    >
      {Icon.refresh(13)}
      Retry
    </button>
  );

  const live = state === "running" ? member?.activity ?? null : null;
  const steps = live ? live.steps : task.steps;
  const tools = live ? live.recent : task.tools;
  const currentTool = live?.current ?? null;
  const hasSteps = steps.length > 0;
  const hasTools = tools.length > 0 || currentTool !== null;
  const waitingText = state === "waiting_dep"
    ? (task.waiting_for ? `Starts when ${task.waiting_for} is done.` : "Waiting for dependencies.")
    : null;
  const showDoneToolSummary =
    state === "done" && !hasSteps && !hasTools && taskMessages.length === 0 && (!task.note || task.tool_count > 0);

  return (
    <details className={compact ? "task task-narrow" : "task"}>
      <summary>
        <span className={`st ${statusIconClass}`}>{statusIcon}</span>
        {compact ? (
          <>
            <span className="task-l1">
              <span className={`tag ${prov.colorClass}`}>{prov.name} · {task.label}</span>
              <span className={statusClass}>{statusContent}</span>
            </span>
            <span className={`task-l2${isMutedTitle ? " muted" : ""}`}>
              <span className="cut">{task.title}</span>
              {fileChips}
              {quickRetry}
            </span>
          </>
        ) : (
          <>
            <span className={`tag ${prov.colorClass}`}>{prov.name} · {task.label}</span>
            <span className={`task-title${isMutedTitle ? " muted" : ""}`}>{task.title}</span>
            {fileChips}
            <span className={statusClass}>{statusContent}</span>
            {quickRetry}
          </>
        )}
        <span className="chev">{Icon.chevronDown(16)}</span>
      </summary>
      <div className="task-detail">
        {(hasSteps || hasTools) && (
          <div className={`task-cols${hasSteps && hasTools ? "" : " single"}`}>
            {hasSteps && (
              <div>
                <h2>Steps</h2>
                <ul className="task-steps">
                  {steps.map((s, i) => (
                    <li key={i} className={s.status === "in_progress" ? "cur" : undefined}>
                      <span className={`st ${STEP_CLASS[s.status]}`}>{STEP_ICON[s.status]()}</span>
                      <span className="act-title">{s.title}</span>
                    </li>
                  ))}
                </ul>
              </div>
            )}
            {hasTools && (
              <div>
                <h2>Recent tools</h2>
                <ul className="task-tools">
                  {groupRuns(tools).map((t, i) => (
                    <li key={i}>
                      <b>{t.tool}</b>
                      <span className="mono" title={t.detail}>{shortDetail(t.detail)}{t.count > 1 && ` ×${t.count}`}</span>
                      <span className="num">{t.seconds >= 1 ? duration(t.seconds) : ""}</span>
                    </li>
                  ))}
                  {currentTool && (
                    <li className="cur">
                      <b>{currentTool.tool}</b>
                      <span className="mono" title={currentTool.detail}>{shortDetail(currentTool.detail)}</span>
                      <Elapsed key={currentTool.started_at} since={currentTool.started_at} className="num" />
                    </li>
                  )}
                </ul>
              </div>
            )}
          </div>
        )}
        {task.note && <div className={isErrorState ? "small err" : "small muted"}>{task.note}</div>}
        {!task.note && waitingText && <div className="small muted">{waitingText}</div>}
        {showDoneToolSummary && (
          <div className="small muted num">
            {task.tool_count} {task.tool_count === 1 ? "tool call" : "tool calls"}
          </div>
        )}
        {state === "cancelled" && !hasSteps && !hasTools && !task.note && taskMessages.length === 0 && (
          <div className="small muted">Cancelled.</div>
        )}
        {taskMessages.length > 0 && (
          <div className="task-talk">
            <h2>
              Between providers · {taskMessages.length} {taskMessages.length === 1 ? "message" : "messages"}
            </h2>
            {taskMessages.map((m) => {
              const mention = findMentionedTarget(m.body, m.from, members);
              const colorClass = memberColorClass(m.from, members);
              const body = conciseMessageBody(m, mention?.token ?? null);
              const atts = m.attachments ?? [];
              return (
                <div key={m.id} className="task-talk-msg">
                  <b className={`task-talk-who ${colorClass}`}>
                    {mention ? `${m.from} → ${mention.target}` : m.from}
                  </b>
                  <span className="task-talk-body">
                    {body ? renderTalkBody(body, onOpenPath, onOpenCanvas) : null}
                    {atts.map((att) => (
                      <button
                        key={att.id}
                        type="button"
                        className="task-file"
                        title={isCanvasPath(att.path) && onOpenCanvas ? `${att.path}\nOpen Canvas` : att.path}
                        onClick={() => openAttachment(att)}
                      >
                        {isCanvasPath(att.path) ? Icon.canvas(13) : att.mime.startsWith("image/") ? Icon.image(13) : Icon.file(13)}
                        <span className="cut">{att.name}</span>
                      </button>
                    ))}
                  </span>
                </div>
              );
            })}
          </div>
        )}
        {actionError && <div className="small err">{actionError}</div>}
        {!isTerminal && (
          <div className="task-acts">
            {isErrorState && (
              <button type="button" className="pri" disabled={busy} onClick={() => void run("retry")}>
                Retry
              </button>
            )}
            <button type="button" className="btn" disabled={busy} onClick={() => void run("done")}>
              Mark done
            </button>
            <button type="button" className="btn" disabled={busy} onClick={() => void run("cancel")}>
              Cancel
            </button>
          </div>
        )}
      </div>
    </details>
  );
}

export function TaskBlock({
  plan,
  members,
  messages,
  compact,
  onAction,
  onOpenFile,
  onOpenPath,
  onOpenCanvas,
}: TaskBlockProps) {
  if (!plan.tasks.length) return null;
  const byMemberId = new Map(members.map((m) => [m.id, m]));

  return (
    <div className="tasks" role="group" aria-label="Tasks">
      {plan.tasks.map((task) => (
        <TaskRow
          key={task.id}
          task={task}
          member={byMemberId.get(task.member_id)}
          members={members}
          messages={messages}
          compact={compact}
          onAction={onAction}
          onOpenFile={onOpenFile}
          onOpenPath={onOpenPath}
          onOpenCanvas={onOpenCanvas}
        />
      ))}
    </div>
  );
}

export default TaskBlock;
