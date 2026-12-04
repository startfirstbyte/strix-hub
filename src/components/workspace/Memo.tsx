import { hub, roleColor, timeOf, type Attachment, type Digest, type Handoff, type Memo as MemoData, type Message } from "../../lib/api";
import { Icon } from "../../lib/icons";
import { usePoll } from "../../stores/poll";

const KIND: Record<string, string> = {
  decision: "Decision",
  constraint: "Constraint",
  question: "Open question",
  fact: "Fact",
};

export default function Memo(props: { code: string; files: Attachment[]; onOpenFile: (f: Attachment) => void }) {
  const { code } = props;
  const memo = usePoll<MemoData>(() => hub.memo(code), 5000, [code]);
  const digests = usePoll<Digest[]>(() => hub.digests(code), 5000, [code]);
  const room = usePoll<{ handoffs: Handoff[] }>(() => hub.room(code), 5000, [code]);
  const msgs = usePoll<Message[]>(() => hub.messages(code, 0), 5000, [code]);

  const latest = [...(digests.data ?? [])].reverse().find((d) => d.kind === "digest");
  const accepted = (room.data?.handoffs ?? []).filter((h) => h.status === "approved");
  const exchanges = (msgs.data ?? []).filter((m) => m.kind === "chat" && m.role);
  const proposedMemory = (memo.data?.memory ?? []).filter((m) => m.status !== "active");
  const activeMemory = (memo.data?.memory ?? []).filter((m) => m.status === "active");

  async function decideMemory(id: number, ok: boolean) {
    await hub.decideMemory(id, ok);
    void memo.reload();
  }

  return (
    <div className="scroll">
      <div className="memo">
        <section>
          <h2>Summary</h2>
          {latest ? <div className="digest">{latest.body}</div> : <p className="muted small">The secretary has not written a summary yet.</p>}
        </section>

        <section>
          <h2>You accepted</h2>
          <ul className="list">
            {accepted.map((h) => <li key={h.id}>Handoff to <b>{h.to_role}</b>: {h.brief}</li>)}
            {activeMemory.map((m) => (
              <li key={`m${m.id}`}><span className="kind">{KIND[m.kind] ?? m.kind} for every room of this project</span><div>{m.text}</div></li>
            ))}
            {accepted.length + activeMemory.length === 0 && <li className="muted small">Nothing yet.</li>}
          </ul>
        </section>

        {proposedMemory.length > 0 && (
          <section>
            <h2>Waiting for you</h2>
            <ul className="list">
              {proposedMemory.map((m) => (
                <li key={m.id} className="row" style={{ alignItems: "flex-start" }}>
                  <div className="grow">
                    <span className="kind">{m.status === "remove_proposed" ? "Remove from project memory" : "Add to project memory"}</span>
                    <div>{m.text}</div>
                  </div>
                  <button className="pri" onClick={() => void decideMemory(m.id, true)}>Accept</button>
                  <button className="btn" onClick={() => void decideMemory(m.id, false)}>Reject</button>
                </li>
              ))}
            </ul>
          </section>
        )}

        <section>
          <h2>Notes</h2>
          <ul className="list">
            {(memo.data?.notes ?? []).map((n) => (
              <li key={n.id} style={{ opacity: n.resolved ? 0.6 : 1 }}>
                <span className="kind">{KIND[n.kind] ?? n.kind}{n.by ? `, ${n.by}` : ""}</span>
                <div>{n.text}</div>
              </li>
            ))}
            {(memo.data?.notes ?? []).length === 0 && <li className="muted small">No decisions or questions recorded.</li>}
          </ul>
        </section>

        <section>
          <h2>Files</h2>
          <ul className="list">
            {props.files.map((f) => (
              <li key={f.id}>
                <button className="card-file" style={{ border: 0, background: "none", padding: 0, marginTop: 0 }} onClick={() => props.onOpenFile(f)}>
                  <span style={{ color: "var(--ink-2)" }}>{f.mime.startsWith("image/") ? Icon.image(18) : Icon.file(18)}</span>
                  <span className="grow"><span style={{ display: "block", fontWeight: 500 }}>{f.name}</span>
                    <span className="small muted">{f.path}{f.from ? `, ${f.from}` : ""}, {timeOf(f.created_at)}</span></span>
                  <span className="small muted">Open</span>
                </button>
              </li>
            ))}
            {props.files.length === 0 && <li className="muted small">No files shared yet.</li>}
          </ul>
        </section>

        <section>
          <h2>Agent exchanges</h2>
          <ul className="list">
            {exchanges.slice(-50).reverse().map((m) => (
              <li key={m.id}>
                <div className="meta"><b style={{ color: roleColor(m.role) }}>{m.role}</b><span>{m.from}</span><span>{timeOf(m.created_at)}</span></div>
                <pre>{m.body}</pre>
              </li>
            ))}
            {exchanges.length === 0 && <li className="muted small">Agents have not said anything yet.</li>}
          </ul>
        </section>
      </div>
    </div>
  );
}
