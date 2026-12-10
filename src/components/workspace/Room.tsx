import { useCallback, useEffect, useMemo, useState } from "react";
import { hub, type Attachment, type Env, type Handoff, type Member, type MemoryPause, type PermissionRequest, type RoomInfo } from "../../lib/api";
import { Icon } from "../../lib/icons";
import { usePoll } from "../../stores/poll";
import Chat from "./Chat";
import CanvasPanel from "./Canvas";
import Splitter, { useChatWidth } from "./Splitter";
import EnvPopover from "../inspector/EnvPopover";
import Members from "../inspector/Members";
import AddAgent from "../inspector/AddAgent";
import JoinRole from "../inspector/JoinRole";
import ProvidersDialog from "../inspector/ProvidersDialog";
import FileViewer from "../inspector/FileViewer";
import type { FileRef } from "../../lib/reply";

/** Màu chấm trên nút nhánh: đỏ khi PR lỗi CI, vàng khi đang chạy. */
function prDot(env: Env | null): string | null {
  const open = env?.prs.filter((p) => p.state === "open" || p.state === "draft") ?? [];
  if (open.some((p) => p.checks === "fail" || p.conflict)) return "var(--err)";
  if (open.some((p) => p.checks === "pending")) return "var(--warn)";
  return null;
}

/** Trạng thái hiện tại của một provider trong phòng dùng nhãn. */
function ProviderState({ member, waitingPermission }: { member: Member; waitingPermission: boolean }) {
  if (waitingPermission) return <span className="member-state ask">Needs you</span>;
  if (member.status === "working") return <span className="member-state on">{Icon.spinner(14)}Working</span>;
  if (member.wake_error && member.status !== "working") {
    return <span className="member-state err" title={member.wake_error}>Wake failed</span>;
  }
  if (member.status === "offline") return <span className="member-state err">Offline</span>;
  return <span className="member-state">Idle</span>;
}

export default function Room({ code, onOpenRoles }: { code: string; onOpenRoles: () => void }) {
  const [canvasOpen, setCanvasOpen] = useState(false);
  const [canvasFull, setCanvasFull] = useState(false);
  const [chatWidth, setChatWidth] = useChatWidth();
  const [envOpen, setEnvOpen] = useState(false);
  const [dialog, setDialog] = useState<null | "members" | "invite" | "providers">(null);
  const [file, setFile] = useState<Attachment | null>(null);
  const [localFile, setLocalFile] = useState<FileRef | null>(null);
  const [perms, setPerms] = useState<PermissionRequest[]>([]);

  const room = usePoll<{ room: RoomInfo; members: Member[]; handoffs: Handoff[]; memory_pause?: MemoryPause | null }>(() => hub.room(code), 3000, [code]);
  const env = usePoll<Env>(() => hub.env(code), 8000, [code]);
  const files = usePoll<Attachment[]>(() => hub.files(code), 5000, [code]);

  const info = room.data?.room;
  const isLabels = info?.flow === "labels";
  const lowMemory = room.data?.memory_pause;
  const agents = room.data?.members ?? [];
  const activeAgents = isLabels ? agents.filter((m) => m.status !== "removed") : agents;
  const hasMaster = agents.some((m) => m.master);
  const dot = prDot(env.data);
  const newcomer = agents.find((m) => m.status === "waiting_role" && !m.launched);
  const branch = env.data?.git?.branch;

  const loadPerms = useCallback(async () => {
    if (!isLabels) return;
    try {
      setPerms(await hub.permissions(code));
    } catch {
      /* bỏ qua lỗi poll tạm thời */
    }
  }, [code, isLabels]);

  useEffect(() => {
    if (!isLabels) {
      setPerms([]);
      return;
    }
    let alive = true;
    const tick = async () => {
      try {
        const ps = await hub.permissions(code);
        if (alive) setPerms(ps);
      } catch {
        /* bỏ qua lỗi poll tạm thời */
      }
    };
    void tick();
    const t = window.setInterval(() => void tick(), 3000);
    return () => {
      alive = false;
      window.clearInterval(t);
    };
  }, [code, isLabels]);

  const waitingPermissionIds = useMemo(
    () => new Set(perms.filter((p) => p.status === "pending").map((p) => p.member_id)),
    [perms],
  );

  const hasClaude = activeAgents.some((m) => m.app === "claude_code");
  const hasAgy = activeAgents.some((m) => m.app === "antigravity");
  const hasCodex = activeAgents.some((m) => m.app === "codex");
  const missingProviderLabel = !hasClaude && !hasAgy
    ? "Add provider"
    : !hasClaude
      ? "Add Claude"
      : !hasAgy
        ? "Add Antigravity"
        : !hasCodex ? "Add Codex" : null;

  if (room.error && !info) {
    return <div className="empty"><p className="err">{room.error}</p></div>;
  }

  return (
    <>
      <section className={canvasOpen ? "room split" : "room"} aria-label="Room"
        style={canvasOpen ? (canvasFull ? { display: "none" } : { flexBasis: chatWidth }) : undefined}>
        <header className="room-head">
          <div className="grow">
            <div className="small muted cut">{info?.project ?? "No folder"}</div>
            {isLabels ? (
              <h1 className="cut">{info?.name ?? "…"}</h1>
            ) : (
              <div className="row" style={{ gap: 12, alignItems: "baseline", flexWrap: "wrap" }}>
                <h1>{info?.name ?? "…"}</h1>
                <button className="btn small" style={{ minHeight: 0, padding: "2px 6px" }} onClick={() => setDialog("members")}>
                  {agents.length} {agents.length === 1 ? "agent" : "agents"}
                </button>
                {(info?.pending_permissions ?? 0) > 0 && (
                  <span className="chip">{info?.pending_permissions} waiting for permission</span>
                )}
              </div>
            )}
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
            {isLabels ? (
              missingProviderLabel && (
                <button
                  type="button"
                  className={activeAgents.length === 0 ? "pri small" : "btn small"}
                  style={{ display: "inline-flex", alignItems: "center", gap: 6, minHeight: 36, padding: "6px 12px", whiteSpace: "nowrap", marginLeft: 4 }}
                  onClick={() => setDialog("providers")}
                >
                  {Icon.plus(15)}
                  {missingProviderLabel}
                </button>
              )
            ) : (
              <button className="pri icon-btn" style={{ padding: 0, display: "inline-flex", alignItems: "center", justifyContent: "center" }}
                aria-label="Add agent" title="Add agent" onClick={() => setDialog("invite")}>
                {Icon.addAgent()}
              </button>
            )}
            {envOpen && (
              <EnvPopover
                code={code}
                env={env.data}
                projectId={env.data?.project_id ?? info?.project_id ?? null}
                isLabels={isLabels}
                onReload={env.reload}
                onClose={() => setEnvOpen(false)}
                onMembers={() => { setEnvOpen(false); setDialog(isLabels ? "providers" : "members"); }}
                onRoles={() => { setEnvOpen(false); onOpenRoles(); }}
              />
            )}
          </div>
        </header>
        {isLabels && !canvasOpen && (
          <div className="members-strip" aria-label="Providers in this room">
            {activeAgents.map((m) => (
              <button
                key={m.id}
                type="button"
                className="member-pill"
                style={{ cursor: "pointer" }}
                onClick={() => setDialog("providers")}
              >
                <span className={`pdot ${m.app === "codex" ? "c-codex" : m.app === "claude_code" ? "c-claude" : "c-agy"}`} />
                <b>{m.label}</b>
                {m.master && (
                  <span role="img" title="Master" aria-label="Master" style={{ color: "var(--accent)", display: "inline-flex" }}>
                    {Icon.star(14, true)}
                  </span>
                )}
                <span className="muted">{m.labels?.length ? m.labels.map((l) => l.name).join(" · ") : "No labels"}</span>
                <span className="member-sep" />
                <ProviderState member={m} waitingPermission={waitingPermissionIds.has(m.id)} />
              </button>
            ))}
            <button type="button" className="btn small" style={{ minHeight: 32, padding: "2px 10px" }} onClick={() => setDialog("providers")}>
              {Icon.edit(14)}Edit labels
            </button>
          </div>
        )}
        {isLabels && canvasOpen && activeAgents.length > 0 && (
          <div className="members-grid" aria-label="Providers in this room">
            {activeAgents.map((m) => (
              <button
                key={m.id}
                type="button"
                className="member-card"
                style={{ border: 0, textAlign: "left", cursor: "pointer" }}
                onClick={() => setDialog("providers")}
              >
                <span className="member-card-top">
                  <span className={`pdot ${m.app === "codex" ? "c-codex" : m.app === "claude_code" ? "c-claude" : "c-agy"}`} />
                  <b className="cut">{m.label}</b>
                  {m.master && (
                    <span role="img" title="Master" aria-label="Master" style={{ color: "var(--accent)", display: "inline-flex" }}>
                      {Icon.star(13, true)}
                    </span>
                  )}
                  <ProviderState member={m} waitingPermission={waitingPermissionIds.has(m.id)} />
                </span>
                <span className="member-card-labs" style={{ display: "block" }}>
                  {m.labels?.length ? m.labels.map((l) => l.name).join(" · ") : "No labels"}
                </span>
              </button>
            ))}
          </div>
        )}
        {lowMemory && (
          <div className="strip small" role="status" style={{ margin: "0 32px 8px" }}>
            Low memory ({lowMemory.free_percent}% free): Strix is not starting new turns. Running turns continue and messages are kept; agents wake again at {lowMemory.resume_percent}% free.
          </div>
        )}
        <Chat code={code} members={agents} handoffs={room.data?.handoffs ?? []} files={files.data ?? []}
          compact={canvasOpen} hasFolder={info ? !!info.folder : undefined} isLabels={isLabels}
          onChanged={() => { void room.reload(); void files.reload(); if (isLabels) void loadPerms(); }}
          onOpenFile={setFile} onOpenPath={setLocalFile} onOpenCanvas={() => setCanvasOpen(true)} />
      </section>
      {canvasOpen && !canvasFull && <Splitter onResize={setChatWidth} />}
      {canvasOpen && (
        <CanvasPanel code={code} version={env.data?.canvas_version ?? 0} full={canvasFull}
          isLabels={isLabels} members={activeAgents}
          onExpand={() => setCanvasFull(!canvasFull)} onClose={() => { setCanvasOpen(false); setCanvasFull(false); }} />
      )}
      {!isLabels && dialog === "members" && (
        <Members code={code} members={room.data?.members ?? []} env={env.data} onClose={() => setDialog(null)}
          onChanged={() => { void room.reload(); void env.reload(); }} />
      )}
      {!isLabels && dialog === "invite" && info && <AddAgent room={info} hasMaster={hasMaster} onClose={() => setDialog(null)} onAdded={() => void room.reload()} />}
      {!isLabels && newcomer && dialog === null && <JoinRole member={newcomer} hasMaster={hasMaster} onDone={() => void room.reload()} />}
      {isLabels && dialog === "providers" && info && (
        <ProvidersDialog
          room={info}
          members={activeAgents}
          waitingPermissionIds={waitingPermissionIds}
          onClose={() => setDialog(null)}
          onChanged={() => { void room.reload(); void env.reload(); void loadPerms(); }}
        />
      )}
      {file && <FileViewer file={file} onClose={() => setFile(null)} />}
      {localFile && <FileViewer local={localFile} onClose={() => setLocalFile(null)} />}
    </>
  );
}
