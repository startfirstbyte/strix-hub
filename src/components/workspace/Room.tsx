import { useState } from "react";
import { hub, type Attachment, type Env, type Handoff, type Member, type RoomInfo } from "../../lib/api";
import { Icon } from "../../lib/icons";
import { usePoll } from "../../stores/poll";
import Chat from "./Chat";
import Memo from "./Memo";
import CanvasPanel from "./Canvas";
import EnvPopover from "../inspector/EnvPopover";
import Members from "../inspector/Members";
import Invite from "../inspector/Invite";
import FileViewer from "../inspector/FileViewer";

/** Màu chấm trên nút nhánh: đỏ khi PR lỗi CI, vàng khi đang chạy. */
function prDot(env: Env | null): string | null {
  const open = env?.prs.filter((p) => p.state === "open" || p.state === "draft") ?? [];
  if (open.some((p) => p.checks === "fail" || p.conflict)) return "var(--err)";
  if (open.some((p) => p.checks === "pending")) return "var(--warn)";
  return null;
}

export default function Room({ code }: { code: string }) {
  const [tab, setTab] = useState<"chat" | "memo">("chat");
  const [canvasOpen, setCanvasOpen] = useState(false);
  const [envOpen, setEnvOpen] = useState(false);
  const [dialog, setDialog] = useState<null | "members" | "invite">(null);
  const [file, setFile] = useState<Attachment | null>(null);

  const room = usePoll<{ room: RoomInfo; members: Member[]; handoffs: Handoff[] }>(() => hub.room(code), 3000, [code]);
  const env = usePoll<Env>(() => hub.env(code), 8000, [code]);
  const files = usePoll<Attachment[]>(() => hub.files(code), 5000, [code]);

  const info = room.data?.room;
  const agents = (room.data?.members ?? []).filter((m) => m.app !== "secretary");
  const hasSecretary = (room.data?.members ?? []).some((m) => m.app === "secretary");
  const dot = prDot(env.data);
  const branch = env.data?.git?.branch;

  if (room.error && !info) {
    return <div className="empty"><p className="err">{room.error}</p></div>;
  }

  return (
    <>
      <section className={canvasOpen ? "room split" : "room"} aria-label="Room">
        <header className="room-head">
          <div className="grow">
            <div className="small muted">{info?.project ?? "No folder"}</div>
            <div className="row" style={{ gap: 12, alignItems: "baseline", flexWrap: "wrap" }}>
              <h1>{info?.name ?? "…"}</h1>
              <button className="btn small" style={{ minHeight: 0, padding: "2px 6px" }} onClick={() => setDialog("members")}>
                {agents.length} {agents.length === 1 ? "agent" : "agents"}
              </button>
            </div>
          </div>
          <div className="row" style={{ gap: 2, position: "relative" }}>
            <button className="btn icon-btn" aria-haspopup="dialog" aria-expanded={envOpen}
              aria-label={`Environment and changes${branch ? `: ${branch}` : ""}`}
              title={branch ? `${branch}${dot === "var(--err)" ? ", a PR needs attention" : ""}` : "Environment and changes"}
              onClick={() => setEnvOpen(!envOpen)}>
              {Icon.branch()}
              {dot && <span className="dot" style={{ background: dot }} />}
            </button>
            <button className="btn icon-btn" aria-pressed={canvasOpen} aria-label={canvasOpen ? "Close canvas" : "Open canvas"}
              title={canvasOpen ? "Close canvas" : "Open canvas"} onClick={() => setCanvasOpen(!canvasOpen)}>
              {Icon.canvas()}
            </button>
            <button className="pri icon-btn" style={{ padding: 0, display: "inline-flex", alignItems: "center", justifyContent: "center" }}
              aria-label="Add agent" title="Add agent" onClick={() => setDialog("invite")}>
              {Icon.addAgent()}
            </button>
            {envOpen && (
              <EnvPopover code={code} env={env.data} onReload={env.reload} onClose={() => setEnvOpen(false)}
                onMembers={() => { setEnvOpen(false); setDialog("members"); }}
                onMemo={() => { setEnvOpen(false); setTab("memo"); }} />
            )}
          </div>
        </header>
        <div className="tabs" role="tablist">
          <button className="tab" role="tab" aria-selected={tab === "chat"} onClick={() => setTab("chat")}>Chat</button>
          <button className="tab" role="tab" aria-selected={tab === "memo"} onClick={() => setTab("memo")}>Memo</button>
        </div>
        {tab === "chat" ? (
          <Chat code={code} handoffs={room.data?.handoffs ?? []} files={files.data ?? []} hasSecretary={hasSecretary} compact={canvasOpen}
            onChanged={room.reload} onOpenFile={setFile} />
        ) : (
          <Memo code={code} files={files.data ?? []} onOpenFile={setFile} />
        )}
      </section>
      {canvasOpen && <CanvasPanel code={code} version={env.data?.canvas_version ?? 0} onClose={() => setCanvasOpen(false)} />}
      {dialog === "members" && (
        <Members members={room.data?.members ?? []} env={env.data} onClose={() => setDialog(null)}
          onChanged={() => { void room.reload(); void env.reload(); }} />
      )}
      {dialog === "invite" && info && <Invite room={info} onClose={() => setDialog(null)} />}
      {file && <FileViewer file={file} onClose={() => setFile(null)} />}
    </>
  );
}
