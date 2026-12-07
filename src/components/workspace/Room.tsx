import { useState } from "react";
import { hub, type Attachment, type Env, type Handoff, type Member, type MemoryPause, type RoomInfo } from "../../lib/api";
import { Icon } from "../../lib/icons";
import { usePoll } from "../../stores/poll";
import Chat from "./Chat";
import Memo from "./Memo";
import CanvasPanel from "./Canvas";
import EnvPopover from "../inspector/EnvPopover";
import Members from "../inspector/Members";
import AddAgent from "../inspector/AddAgent";
import JoinRole from "../inspector/JoinRole";
import FileViewer from "../inspector/FileViewer";

/** Màu chấm trên nút nhánh: đỏ khi PR lỗi CI, vàng khi đang chạy. */
function prDot(env: Env | null): string | null {
  const open = env?.prs.filter((p) => p.state === "open" || p.state === "draft") ?? [];
  if (open.some((p) => p.checks === "fail" || p.conflict)) return "var(--err)";
  if (open.some((p) => p.checks === "pending")) return "var(--warn)";
  return null;
}

export default function Room({ code, onOpenRoles }: { code: string; onOpenRoles: () => void }) {
  const [tab, setTab] = useState<"chat" | "memo">("chat");
  const [canvasOpen, setCanvasOpen] = useState(false);
  const [canvasFull, setCanvasFull] = useState(false);
  const [envOpen, setEnvOpen] = useState(false);
  const [dialog, setDialog] = useState<null | "members" | "invite">(null);
  const [file, setFile] = useState<Attachment | null>(null);

  const room = usePoll<{ room: RoomInfo; members: Member[]; handoffs: Handoff[]; memory_pause?: MemoryPause | null }>(() => hub.room(code), 3000, [code]);
  const env = usePoll<Env>(() => hub.env(code), 8000, [code]);
  const files = usePoll<Attachment[]>(() => hub.files(code), 5000, [code]);

  const info = room.data?.room;
  const lowMemory = room.data?.memory_pause;
  const agents = (room.data?.members ?? []).filter((m) => m.app !== "secretary");
  const hasSecretary = (room.data?.members ?? []).some((m) => m.app === "secretary");
  const dot = prDot(env.data);
  const newcomer = agents.find((m) => m.status === "waiting_role" && !m.launched);
  const branch = env.data?.git?.branch;

  if (room.error && !info) {
    return <div className="empty"><p className="err">{room.error}</p></div>;
  }

  return (
    <>
      <section className={canvasOpen ? "room split" : "room"} aria-label="Room" style={canvasOpen && canvasFull ? { display: "none" } : undefined}>
        <header className="room-head">
          <div className="grow">
            <div className="small muted">{info?.project ?? "No folder"}</div>
            <div className="row" style={{ gap: 12, alignItems: "baseline", flexWrap: "wrap" }}>
              <h1>{info?.name ?? "…"}</h1>
              <button className="btn small" style={{ minHeight: 0, padding: "2px 6px" }} onClick={() => setDialog("members")}>
                {agents.length} {agents.length === 1 ? "agent" : "agents"}
              </button>
              {(info?.pending_permissions ?? 0) > 0 && (
                <button className="chip" onClick={() => setTab("chat")}>{info?.pending_permissions} waiting for permission</button>
              )}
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
              <EnvPopover code={code} env={env.data} projectId={env.data?.project_id ?? info?.project_id ?? null} onReload={env.reload} onClose={() => setEnvOpen(false)}
                onMembers={() => { setEnvOpen(false); setDialog("members"); }}
                onMemo={() => { setEnvOpen(false); setTab("memo"); }}
                onRoles={() => { setEnvOpen(false); onOpenRoles(); }} />
            )}
          </div>
        </header>
        {lowMemory && (
          <div className="strip small" role="status" style={{ margin: "0 32px 8px" }}>
            Low memory ({lowMemory.free_percent}% free): Strix is not starting new turns. Running turns continue and messages are kept; agents wake again at {lowMemory.resume_percent}% free.
          </div>
        )}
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
      {canvasOpen && (
        <CanvasPanel code={code} version={env.data?.canvas_version ?? 0} full={canvasFull}
          onExpand={() => setCanvasFull(!canvasFull)} onClose={() => { setCanvasOpen(false); setCanvasFull(false); }} />
      )}
      {dialog === "members" && (
        <Members code={code} members={room.data?.members ?? []} env={env.data} onClose={() => setDialog(null)}
          onChanged={() => { void room.reload(); void env.reload(); }} />
      )}
      {dialog === "invite" && info && <AddAgent room={info} onClose={() => setDialog(null)} onAdded={() => void room.reload()} />}
      {newcomer && dialog === null && <JoinRole member={newcomer} onDone={() => void room.reload()} />}
      {file && <FileViewer file={file} onClose={() => setFile(null)} />}
    </>
  );
}
