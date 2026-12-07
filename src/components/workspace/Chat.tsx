import { useEffect, useRef, useState } from "react";
import {
  hub, roleColor, timeOf,
  type Attachment, type Digest, type Handoff, type Message, type PermissionDecision, type PermissionRequest,
} from "../../lib/api";
import { Icon } from "../../lib/icons";

type Item =
  | { kind: "msg"; at: number; key: string; m: Message }
  | { kind: "digest"; at: number; key: string; d: Digest }
  | { kind: "perm"; at: number; key: string; p: PermissionRequest };

/** Dòng sự kiện cho yêu cầu quyền đã quyết định. */
const PERM_VERB: Record<string, string> = {
  approved_once: "You allowed once",
  approved_always: "You always allowed",
  denied: "You denied",
};

/** Các quy tắc của một yêu cầu, gọn trên một dòng (dòng sự kiện). */
const rulesText = (p: PermissionRequest) =>
  p.rules.length ? p.rules.map((o) => o.rule).join(", ") : p.rule;

/**
 * Bản Antigravity (`command(<tên>)`) của một quy tắc người dùng vừa sửa, theo cùng luật với
 * Hub (`to_agy_rule`, `agy_native`): `command(x)` giữ nguyên; `Bash(<lệnh đơn>)` lấy tên lệnh.
 * Hub vẫn kiểm lại khi duyệt; đây chỉ để cảnh báo trên thẻ khớp ô đang sửa.
 */
function agyRuleOf(rule: string): string | null {
  const meta = /[*()"',]/;
  const r = rule.trim();
  const native = /^command\((.*)\)$/.exec(r);
  if (native) {
    const name = native[1].trim();
    return name && !/\s/.test(name) && !meta.test(name) ? `command(${name})` : null;
  }
  const bash = /^Bash\((.*)\)$/.exec(r);
  if (!bash) return null;
  let inner = bash[1].trim();
  if (inner.endsWith(":*")) inner = inner.slice(0, -2).trim();
  // Lệnh ghép (dấu nối, chuyển hướng, thay thế lệnh, nháy...) không chuyển được.
  if (!inner || /[;|&<>`\n\r]|\$\(/.test(inner)) return null;
  const first = inner.split(/\s+/)[0];
  return meta.test(first) ? null : `command(${first})`;
}

/**
 * Thẻ xin quyền: lệnh ghép được tách thành nhiều quy tắc, mỗi cái một ô chọn và ô sửa;
 * người dùng chọn những quy tắc muốn cấp rồi bấm Allow once / Always / Deny.
 */
function PermissionCard(props: {
  p: PermissionRequest;
  onDecide: (id: number, decision: PermissionDecision, rule?: string, note?: string) => Promise<void>;
}) {
  const { p } = props;
  const agy = p.provider === "antigravity";
  const [rules, setRules] = useState(() => {
    const opts = p.rules.length ? p.rules : [{ rule: p.rule, agy_rule: p.agy_rule }];
    // Antigravity chỉ lưu được quy tắc có bản chuyển đổi: khi có nhiều quy tắc, bỏ chọn sẵn
    // những cái không chuyển được (người dùng vẫn sửa được, vd thành `command(<tên>)`).
    return opts.map((o) => ({ ...o, orig: o.rule, on: !agy || opts.length === 1 || !!o.agy_rule }));
  });
  // Quy tắc chưa sửa: dùng bản Antigravity Hub tính; đã sửa: tính lại theo ô đang nhập.
  const agyOf = (r: (typeof rules)[number]) => (r.rule === r.orig ? r.agy_rule ?? null : agyRuleOf(r.rule));
  // Lệnh nhiều dòng không tách được: không quy tắc nào khớp nó (quy tắc không chứa xuống dòng).
  const noRule = !p.rules.length && !p.rule.trim();
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  // Lệnh nguy hiểm với Antigravity không bao giờ được ghi vào file cấu hình: chỉ còn Deny.
  const denyOnly = p.dangerous && agy;
  const chosen = rules.filter((r) => r.on && r.rule.trim()).map((r) => r.rule.trim());
  const many = rules.length > 1;

  function patch(i: number, change: Partial<(typeof rules)[number]>) {
    setRules((rs) => rs.map((r, j) => (j === i ? { ...r, ...change } : r)));
  }

  async function go(decision: PermissionDecision) {
    setBusy(true);
    try {
      await props.onDecide(p.id, decision, decision === "deny" ? undefined : chosen.join("\n"), decision === "deny" ? note.trim() || undefined : undefined);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="strip" style={p.dangerous ? { border: "1px solid var(--err)" } : undefined} role="group" aria-label={`Permission request from ${p.from}`}>
      <div><b>{p.from}</b>{p.role && <> ({p.role})</>} needs permission to run:</div>
      {p.dangerous && <div className="err small"><b>Risky command</b></div>}
      <pre className="perm-cmd mono">{p.command}</pre>
      {denyOnly || noRule ? (
        <p className="small muted" style={{ margin: 0 }}>
          {noRule && !denyOnly && "This multi-line command can't be split safely, and no rule can match it. "}
          Run it yourself in a terminal if you trust it.
        </p>
      ) : (
        <>
          <div className="small muted">
            {many ? "Rules (one per command; untick any you don't want to grant)" : "Rule"}
          </div>
          {rules.map((r, i) => (
            <div key={i} className="row" style={{ alignItems: "center", gap: 6 }}>
              {many && (
                <input
                  type="checkbox"
                  checked={r.on}
                  aria-label={`Grant ${r.rule}`}
                  onChange={(e) => patch(i, { on: e.target.checked })}
                />
              )}
              <input
                className="field mono"
                style={{ flex: 1 }}
                aria-label={many ? `Rule ${i + 1}` : "Rule"}
                value={r.rule}
                disabled={!r.on}
                onChange={(e) => patch(i, { rule: e.target.value })}
              />
              {agy && r.rule.trim() && !agyOf(r) && (
                <span className="small err" title="Antigravity can only store command(<name>) rules">Not supported by Antigravity</span>
              )}
            </div>
          ))}
          {agy && rules.some((r) => r.on && agyOf(r)) && (
            <div className="small muted">
              Will be saved as <span className="mono">{[...new Set(rules.filter((r) => r.on).map(agyOf).filter(Boolean))].join(", ")}</span> · applies to all Antigravity sessions on this computer
            </div>
          )}
          {p.already_allowed.length > 0 && (
            <div className="small err">
              Already allowed in this project before this request, yet the command was still blocked:{" "}
              <span className="mono">{p.already_allowed.join(", ")}</span>. Either it was approved while that turn was already running, or the rule is not taking effect (allowing it again won't help).
            </div>
          )}
          {p.once_only && (
            <div className="small muted">This command can't be split safely (loop or substitution), so it can only be allowed once.</div>
          )}
        </>
      )}
      <label className="sr" htmlFor={`perm-note-${p.id}`}>Reason for denying (optional)</label>
      <input id={`perm-note-${p.id}`} className="field" placeholder="Reason for denying (optional)" value={note} onChange={(e) => setNote(e.target.value)} />
      <div className="row" style={{ flexWrap: "wrap" }}>
        {!denyOnly && !noRule && <button className="pri" disabled={busy || !chosen.length} onClick={() => void go("once")}>Allow once</button>}
        {!denyOnly && !noRule && !p.dangerous && !p.once_only && (
          <button className="btn" disabled={busy || !chosen.length} onClick={() => void go("always")}>Always allow in this project</button>
        )}
        {/* Theo vai chỉ có với Claude: Antigravity ghi quy tắc vào file dùng chung cả máy. */}
        {!denyOnly && !noRule && !p.dangerous && !p.once_only && !agy && p.role && (
          <button className="btn" disabled={busy || !chosen.length} onClick={() => void go("always_role")}
            title={`Only agents with the ${p.role} role get this rule`}>
            Always allow for {p.role}
          </button>
        )}
        <button className="btn" disabled={busy} onClick={() => void go("deny")}>Deny</button>
      </div>
    </div>
  );
}

/** Tin người dùng: Hub ghi tên "Bạn" cho tin không có thành viên gửi. */
const isMine = (m: Message) => m.kind === "chat" && m.from === "Bạn";

/** Nháp chưa gửi, lưu theo phòng để không mất khi chuyển tab hay rời màn hình chat. */
const DRAFT_PREFIX = "strix.draft.";
const draftKey = (code: string) => `${DRAFT_PREFIX}${code}`;

/** Xoá nháp của các phòng không còn mở, và key danh sách model cũ (trước strix.models.v2). */
export function pruneDrafts(openCodes: string[]) {
  try {
    const open = new Set(openCodes.map(draftKey));
    const stale: string[] = [];
    for (let i = 0; i < localStorage.length; i++) {
      const k = localStorage.key(i);
      if (k && ((k.startsWith(DRAFT_PREFIX) && !open.has(k)) || k === "strix.models")) stale.push(k);
    }
    stale.forEach((k) => localStorage.removeItem(k));
  } catch { /* localStorage bị chặn: bỏ qua */ }
}
function loadDraft(code: string): string {
  try { return localStorage.getItem(draftKey(code)) ?? ""; } catch { return ""; }
}
function saveDraft(code: string, text: string) {
  try {
    if (text) localStorage.setItem(draftKey(code), text);
    else localStorage.removeItem(draftKey(code));
  } catch { /* bộ nhớ đầy hoặc bị chặn: bỏ qua, nháp chỉ còn trong phiên */ }
}

export default function Chat(props: {
  code: string;
  handoffs: Handoff[];
  files: Attachment[];
  hasSecretary: boolean;
  compact?: boolean;
  onChanged: () => void;
  onOpenFile: (f: Attachment) => void;
}) {
  const { code } = props;
  const [messages, setMessages] = useState<Message[]>([]);
  const [digests, setDigests] = useState<Digest[]>([]);
  const [perms, setPerms] = useState<PermissionRequest[]>([]);
  const [text, setText] = useState(() => loadDraft(code));
  const [error, setError] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  const lastId = useRef(0);
  const bottom = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const scroller = useRef<HTMLDivElement>(null);

  // Đổi phòng mà Chat không bị dựng lại: lấy nháp của phòng mới.
  const draftFor = useRef(code);
  useEffect(() => {
    if (draftFor.current === code) return;
    draftFor.current = code;
    setText(loadDraft(code));
  }, [code]);

  const latest = useRef(text);
  latest.current = text;
  function edit(value: string) {
    latest.current = value;
    setText(value);
    saveDraft(code, value);
  }

  useEffect(() => {
    let alive = true;
    lastId.current = 0;
    setMessages([]);
    setPerms([]);
    async function tick() {
      try {
        const fresh = await hub.messages(code, lastId.current);
        if (!alive) return;
        if (fresh.length) {
          lastId.current = fresh[fresh.length - 1].id;
          setMessages((old) => [...old, ...fresh]);
        }
        const ds = await hub.digests(code);
        if (alive) setDigests(ds);
      } catch (e) {
        if (alive) setError(String(e));
      }
      // Yêu cầu quyền lấy riêng: lỗi (Hub cũ chưa có endpoint) không làm hỏng dòng tin.
      try {
        const ps = await hub.permissions(code);
        if (alive) setPerms(ps);
      } catch { /* bỏ qua, lần sau thử lại */ }
    }
    void tick();
    const t = window.setInterval(() => void tick(), 2000);
    return () => { alive = false; window.clearInterval(t); };
  }, [code]);

  // Lỗi thư ký đã qua: ẩn khi sau đó thư ký đã trả lời hay viết bản tin.
  const lastDigestAt = digests.reduce((t, d) => Math.max(t, d.created_at), 0);
  const staleSecretaryError = (m: Message) =>
    m.kind === "event" && (m.body.startsWith("Thư ký chưa chạy được") ? m.created_at <= lastDigestAt : m.body === "Thư ký đã chạy lại được.");

  const items: Item[] = [
    ...messages.filter((m) => m.kind !== "handoff" && !staleSecretaryError(m)).map((m) => ({ kind: "msg" as const, at: m.created_at, key: `m${m.id}`, m })),
    ...digests.map((d) => ({ kind: "digest" as const, at: d.created_at, key: `d${d.id}`, d })),
    // Yêu cầu đã quyết định thành dòng sự kiện (bỏ expired); yêu cầu đang chờ hiện thành thẻ ở cuối.
    ...perms.filter((p) => p.status in PERM_VERB).map((p) => ({ kind: "perm" as const, at: p.decided_at ?? p.created_at, key: `p${p.id}`, p })),
  ].sort((a, b) => a.at - b.at || a.key.localeCompare(b.key));
  const pendingPerms = perms.filter((p) => p.status === "pending");

  useEffect(() => {
    if (stick.current) bottom.current?.scrollIntoView({ block: "end" });
  }, [items.length, pendingPerms.length]);

  async function send() {
    const t = text.trim();
    if (!t || sending) return;
    setSending(true);
    setError(null);
    const room = code;
    try {
      await hub.say(room, t);
      // Chỉ xóa nháp nếu người dùng chưa gõ thêm trong lúc đang gửi.
      if (draftFor.current !== room ? loadDraft(room).trim() === t : latest.current.trim() === t) {
        saveDraft(room, "");
        if (draftFor.current === room) setText("");
      }
      stick.current = true;
      props.onChanged();
    } catch (e) {
      setError(String(e));
    } finally {
      setSending(false);
    }
  }

  async function decide(id: number, approve: boolean) {
    try {
      await hub.decideHandoff(id, approve);
      props.onChanged();
    } catch (e) {
      setError(String(e));
    }
  }

  /** Lỗi từ Hub (ví dụ quy tắc quá rộng) hiện ở ô lỗi của composer; thành công thì tải lại ngay. */
  async function decidePerm(id: number, decision: PermissionDecision, rule?: string, note?: string) {
    setError(null);
    try {
      await hub.decidePermission(id, decision, rule, note);
      props.onChanged();
      setPerms(await hub.permissions(code));
    } catch (e) {
      setError(String(e));
    }
  }

  const fileFor = (m: Message) => props.files.find((f) => f.message_id === m.id);
  const proposed = props.handoffs.filter((h) => h.status === "proposed");

  return (
    <>
      <div className="scroll" ref={scroller}
        onScroll={(e) => { const el = e.currentTarget; stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80; }}>
        <div className="timeline">
          {items.length === 0 && (
            <div className="empty" style={{ height: 240 }}>
              <p>No messages yet.</p>
              <p className="small">Add agents with the button at the top right, then describe what you need.</p>
            </div>
          )}
          {items.map((it) => {
            if (it.kind === "digest") {
              const d = it.d;
              return (
                <div key={it.key} style={{ display: "contents" }}>
                  {d.kind === "answer" && d.question && (
                    <div className="me"><div className="bubble">{d.question}</div><div className="meta">To secretary {timeOf(d.created_at)}</div></div>
                  )}
                  <div className="them" style={{ maxWidth: "88%" }}>
                    <div className="meta"><b style={{ color: "var(--accent)" }}>Secretary</b>{timeOf(d.created_at)}</div>
                    <div className="digest">{d.body || <span className="muted">Thinking…</span>}</div>
                  </div>
                </div>
              );
            }
            if (it.kind === "perm") {
              return <div key={it.key} className="event">{PERM_VERB[it.p.status]}: <span className="mono">{rulesText(it.p)}</span></div>;
            }
            const m = it.m;
            if (m.kind === "event") return <div key={it.key} className="event">{m.body}</div>;
            if (isMine(m)) {
              return (
                <div key={it.key} className="me"><div className="bubble">{m.body}</div><div className="meta">{timeOf(m.created_at)}</div></div>
              );
            }
            const f = fileFor(m);
            return (
              <div key={it.key} className="them">
                <div className="meta">
                  <b style={{ color: roleColor(m.role) }}>{m.role ?? m.from}</b>
                  {m.role && <span>{m.from}</span>}
                  <span>{timeOf(m.created_at)}</span>
                </div>
                <div className="bubble">
                  <pre style={{ lineHeight: 1.6 }}>{m.body}</pre>
                  {f && (
                    <button className="card-file" onClick={() => props.onOpenFile(f)}>
                      <span style={{ color: "var(--ink-2)" }}>{f.mime.startsWith("image/") ? Icon.image(18) : Icon.file(18)}</span>
                      <span className="grow"><span style={{ display: "block", fontWeight: 500 }}>{f.name}</span>
                        <span className="small muted">{f.path}</span></span>
                    </button>
                  )}
                </div>
              </div>
            );
          })}
          {proposed.map((h) => (
            <div key={`h${h.id}`} className="strip">
              <div><b>{h.from ?? "An agent"}</b> wants to hand off to <b>{h.to_role}</b>: {h.brief}</div>
              <div className="row">
                <button className="pri" onClick={() => void decide(h.id, true)}>Hand off</button>
                <button className="btn" onClick={() => void decide(h.id, false)}>Don't hand off</button>
              </div>
            </div>
          ))}
          {pendingPerms.map((p) => <PermissionCard key={p.id} p={p} onDecide={decidePerm} />)}
          <div ref={bottom} />
        </div>
      </div>
      <div className="composer">
        {error && <p className="err small" style={{ margin: "0 0 6px" }}>{error}</p>}
        <form onSubmit={(e) => { e.preventDefault(); void send(); }}>
          <label htmlFor="msg" className="sr">Message</label>
          <textarea id="msg" className="field" rows={1} value={text}
            placeholder={props.compact ? (props.hasSecretary ? "Message, or @role" : "@role to wake an agent") : props.hasSecretary ? "Message the secretary, or @role to message an agent" : "Message the room, or @role to wake one agent"}
            onChange={(e) => edit(e.target.value)}
            onKeyDown={(e) => { if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); void send(); } }} />
          <button className="pri icon-btn" style={{ padding: 0, display: "inline-flex", alignItems: "center", justifyContent: "center" }}
            aria-label="Send" disabled={sending || !text.trim()}>{Icon.send()}</button>
        </form>
      </div>
    </>
  );
}
