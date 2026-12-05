import { useEffect, useRef, useState } from "react";
import { hub, roleColor, timeOf, type Attachment, type Digest, type Handoff, type Message } from "../../lib/api";
import { Icon } from "../../lib/icons";

type Item =
  | { kind: "msg"; at: number; key: string; m: Message }
  | { kind: "digest"; at: number; key: string; d: Digest };

/** Tin người dùng: Hub ghi tên "Bạn" cho tin không có thành viên gửi. */
const isMine = (m: Message) => m.kind === "chat" && m.from === "Bạn";

/** Nháp chưa gửi, lưu theo phòng để không mất khi chuyển tab hay rời màn hình chat. */
const draftKey = (code: string) => `strix.draft.${code}`;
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
  ].sort((a, b) => a.at - b.at || a.key.localeCompare(b.key));

  useEffect(() => {
    if (stick.current) bottom.current?.scrollIntoView({ block: "end" });
  }, [items.length]);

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
