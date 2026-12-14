import { createPortal } from "react-dom";
import { useMutation, useMutationState, useQueryClient } from "@tanstack/react-query";
import { useLayoutEffect, useMemo, useRef, useState } from "react";
import { hub, type Attachment, type Env, type Handoff, type Member, type PermissionRequest, type RoomDetail, type RoomPermissionMode } from "../../lib/api";
import { Icon } from "../../lib/icons";
import { PROVIDERS } from "../../lib/providers";
import { useHubQuery } from "../../stores/hubQueries";
import Chat, { type ChatEvent } from "./Chat";
import CanvasPanel from "./Canvas";
import Splitter, { useChatWidth } from "./Splitter";
import EnvPopover from "../inspector/EnvPopover";
import Members, { type MemberEvent } from "../inspector/Members";
import AddAgent from "../inspector/AddAgent";
import ProvidersMenuPopover from "../inspector/ProvidersMenuPopover";
import AddProviderPopover from "../inspector/AddProviderPopover";
import { useProviderChanges } from "../inspector/useProviderChanges";
import FileViewer from "../inspector/FileViewer";
import type { FileRef } from "../../lib/reply";

const EMPTY_MEMBERS: Member[] = [];
const EMPTY_HANDOFFS: Handoff[] = [];
const EMPTY_FILES: Attachment[] = [];
const EMPTY_PERMISSIONS: PermissionRequest[] = [];

/** Dots on the branch button: red when PR is CI, yellow when running. */
function prDot(env: Env | null): string | null {
  const open = env?.prs.filter((p) => p.state === "open" || p.state === "draft") ?? [];
  if (open.some((p) => p.checks === "fail" || p.conflict)) return "var(--err)";
  if (open.some((p) => p.checks === "pending")) return "var(--warn)";
  return null;
}

export default function Room({ code, header, onOpenRoles }: { code: string; header: HTMLDivElement | null; onOpenRoles: () => void }) {
  const [canvasState, setCanvasState] = useState<"closed" | "open" | "closing">("closed");
  const canvasOpen = canvasState === "open";
  const canvasMounted = canvasState !== "closed";
  const slideOffset = useRef<number | null>(null);
  const wasFull = useRef(false);
  const [canvasFull, setCanvasFull] = useState(false);
  const [chatWidth, setChatWidth] = useChatWidth();
  const [envOpen, setEnvOpen] = useState(false);
  const [headerPopover, setHeaderPopover] = useState<null | "providers" | "add">(null);
  const [dialog, setDialog] = useState<null | "members" | "invite">(null);
  const [file, setFile] = useState<Attachment | null>(null);
  const [localFile, setLocalFile] = useState<FileRef | null>(null);
  const providersBtnRef = useRef<HTMLButtonElement>(null);
  const addBtnRef = useRef<HTMLButtonElement>(null);
  const chatPane = useRef<HTMLElement>(null);

  useLayoutEffect(() => {
    const first = chatPane.current?.nextElementSibling;
    const canvas = canvasFull ? first : first?.nextElementSibling;
    const finishClose = () => {
      setCanvasState("closed");
      setCanvasFull(false);
    };
    const previous = slideOffset.current;
    slideOffset.current = null;
    const resized = wasFull.current !== canvasFull;
    wasFull.current = canvasFull;
    if (canvasState === "closed" || resized) return;
    if (!first || !canvas?.animate || window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      if (!canvasOpen) finishClose();
      return;
    }

    // Keep pane widths fixed and resume interrupted slides from the visible position.
    const distance = canvas.getBoundingClientRect().right - first.getBoundingClientRect().left;
    const from = previous ?? (canvasOpen ? distance : 0);
    const to = canvasOpen ? 0 : distance;
    const frames = [from, to].map(x => ({ transform: x ? `translateX(${x}px)` : "translateX(0)" }));
    const timing: KeyframeAnimationOptions = { duration: 220, easing: "cubic-bezier(.2, .8, .2, 1)", fill: canvasOpen ? "none" : "forwards" };
    const slides = (canvasFull ? [canvas] : [first, canvas]).map(el => el.animate(frames, timing));
    if (!canvasOpen) slides[0].onfinish = finishClose;
    return () => {
      const progress = slides[0].effect?.getComputedTiming().progress;
      if (progress != null && progress < 1 && first.isConnected) {
        slideOffset.current = from + (to - from) * progress;
      }
      slides[0].onfinish = null;
      slides.forEach(slide => slide.cancel());
    };
  }, [canvasState, canvasFull, canvasOpen]);

  const client = useQueryClient();
  const roomKey = ["room", code, "detail"];
  const room = useHubQuery(roomKey, () => hub.room(code), 3000);
  const env = useHubQuery(["room", code, "env"], () => hub.env(code), 8000);
  const files = useHubQuery(["room", code, "files"], () => hub.files(code), 5000);
  const permissions = useHubQuery(["room", code, "permissions"], () => hub.permissions(code), 2000);

  const info = room.data?.room;
  const isLabels = info?.flow === "labels";
  const lowMemory = room.data?.memory_pause;
  const agents = room.data?.members ?? EMPTY_MEMBERS;
  const activeAgents = isLabels ? agents.filter((m) => m.status !== "removed") : agents;
  const hasMaster = agents.some((m) => m.master);
  const dot = prDot(env.data);
  const branch = env.data?.git?.branch;

  const providerChanges = useProviderChanges(code, room, () => {
    void env.reload();
    void permissions.reload();
  });

  const waitingPermissionIds = useMemo(
    () => new Set(permissions.data?.filter((p) => p.status === "pending").map((p) => p.member_id)),
    [permissions.data],
  );

  const permissionModeMutationKey = ["room", code, "permission-mode"];
  const permissionModeMutationFilter = { mutationKey: permissionModeMutationKey, exact: true };
  const permissionModeSave = useMutation({
    mutationKey: permissionModeMutationKey,
    mutationFn: (mode: RoomPermissionMode) => hub.setPermissionMode(code, mode),
    retry: false,
    onSuccess: async (saved) => {
      await client.cancelQueries({ queryKey: roomKey, exact: true });
      client.setQueryData<RoomDetail>(roomKey, (current) => current && ({
        ...current,
        room: { ...current.room, permission_mode: saved.permission_mode },
      }));
      void room.reloadInBackground();
    },
  });
  const latestPermissionModeSave = useMutationState({ filters: permissionModeMutationFilter }).at(-1);
  const permissionModeError = latestPermissionModeSave?.status === "error"
    ? String(latestPermissionModeSave.error)
    : null;
  const permissionModeSaving = latestPermissionModeSave?.status === "pending";
  const isPermissionModeSaving = () => client.isMutating(permissionModeMutationFilter) > 0;

  function changePermissionMode(mode: RoomPermissionMode) {
    if (!isPermissionModeSaving()) permissionModeSave.mutate(mode);
  }

  const selectedMode = info?.permission_mode ?? null;
  const modeLimits = room.data?.permission_mode_limits;
  const selectedModeError = selectedMode ? modeLimits?.[selectedMode]?.join(" ") || null : null;

  function handleChatEvent(event: ChatEvent) {
    if (event.kind !== "uploadDiscarded") void room.reload();
    if (event.kind === "uploadDiscarded" || (event.kind === "messageSent" && event.hasAttachments)) {
      void files.reload();
    }
  }

  function handlePermissionDecided() {
    void room.reload();
    void env.reload();
    return permissions.reload();
  }

  function handleMemberEvent(event: MemberEvent) {
    void room.reload();
    if (event !== "writerChanged") void env.reload();
    if (event === "memberRemoved" || event === "sessionRestarted") void permissions.reload();
  }

  const missingProviders = PROVIDERS.filter((meta) => !activeAgents.some((m) => m.app === meta.app));
  const addProviderLabel = missingProviders.length === 1 ? `+ ${missingProviders[0].title}` : "+ Provider";
  const providersSummary = activeAgents
    .map((m) => `${m.label}${m.master ? " ★" : ""} · ${m.labels?.length ? m.labels.map((l) => l.name).join(" · ") : "No labels"}`)
    .join(" / ");

  function closeHeaderPopover(which: "providers" | "add", returnFocus: boolean | "providers" | "add" = false) {
    setHeaderPopover(null);
    if (!returnFocus) return;
    const preferred = returnFocus === "providers"
      ? providersBtnRef.current
      : returnFocus === "add"
        ? addBtnRef.current
        : which === "providers"
          ? providersBtnRef.current
          : addBtnRef.current;
    const fallback = which === "providers" ? addBtnRef.current : providersBtnRef.current;
    queueMicrotask(() => {
      const target = preferred?.isConnected ? preferred : fallback;
      target?.focus();
    });
  }

  if (room.error && !info) {
    return <div className="empty"><p className="err">{room.error}</p></div>;
  }

  return (
    <>
      {header && createPortal(
        <div className={isLabels ? "room-head is-labels" : "room-head"} data-tauri-drag-region="">
          <div className="room-crumb" data-tauri-drag-region="">
            <span className="crumb-folder" data-tauri-drag-region="" title={info?.folder ?? info?.project ?? "No folder"}>
              {info?.project ?? "No folder"}
            </span>
            <span className="crumb-sep" data-tauri-drag-region="" aria-hidden="true">/</span>
            {isLabels ? (
              <h1 className="crumb-title" data-tauri-drag-region="" title={info?.name ?? "…"}>{info?.name ?? "…"}</h1>
            ) : (
              <div className="row" data-tauri-drag-region="" style={{ gap: 8, minWidth: 0, flex: 1 }}>
                <h1 className="crumb-title" data-tauri-drag-region="" style={{ flex: "0 1 auto" }} title={info?.name ?? "…"}>{info?.name ?? "…"}</h1>
                <button className="btn-sm" onClick={() => setDialog("members")}>
                  {agents.length} {agents.length === 1 ? "agent" : "agents"}
                </button>
                {(info?.pending_permissions ?? 0) > 0 && (
                  <span className="chip">{info?.pending_permissions} waiting for permission</span>
                )}
              </div>
            )}
          </div>
          {isLabels && (
            <>
              <div className="header-add">
                {missingProviders.length > 0 && (
                  <button
                    ref={addBtnRef}
                    type="button"
                    className="compact-add-pill"
                    aria-haspopup="dialog"
                    aria-expanded={headerPopover === "add"}
                    onClick={() => {
                      setEnvOpen(false);
                      setHeaderPopover((cur) => (cur === "add" ? null : "add"));
                    }}
                  >
                    {addProviderLabel}
                  </button>
                )}
                {headerPopover === "add" && info && missingProviders.length > 0 && (
                  <AddProviderPopover
                    room={info}
                    missingProviders={missingProviders}
                    changes={providerChanges}
                    onClose={(rf) => closeHeaderPopover("add", rf)}
                  />
                )}
              </div>
              <div className="header-providers" role="group" aria-label="Providers in this room">
                {activeAgents.length > 0 && (
                  <button
                    ref={providersBtnRef}
                    type="button"
                    className="compact-pill"
                    aria-haspopup="dialog"
                    aria-expanded={headerPopover === "providers"}
                    title={providersSummary}
                    onClick={() => {
                      setEnvOpen(false);
                      setHeaderPopover((cur) => (cur === "providers" ? null : "providers"));
                    }}
                  >
                    Providers <span className="provider-count">{activeAgents.length}</span>
                    {Icon.chevronDown(14)}
                  </button>
                )}
                {headerPopover === "providers" && info && activeAgents.length > 0 && (
                  <ProvidersMenuPopover
                    room={info}
                    members={activeAgents}
                    waitingPermissionIds={waitingPermissionIds}
                    changes={providerChanges}
                    onClose={(rf) => closeHeaderPopover("providers", rf)}
                  />
                )}
              </div>
            </>
          )}
          <div className="head-actions">
            <button className="btn icon-btn-sm" aria-haspopup="dialog" aria-expanded={envOpen}
              aria-label={`Environment and changes${branch ? `: ${branch}` : ""}`}
              title={branch ? `${branch}${dot === "var(--err)" ? ", a PR needs attention" : ""}` : "Environment and changes"}
              onClick={() => {
                setHeaderPopover(null);
                setEnvOpen(!envOpen);
              }}>
              {Icon.branch(16)}
              {dot && <span className="dot-sm" style={{ background: dot }} />}
            </button>
            <button className="btn icon-btn-sm" aria-pressed={canvasOpen} aria-label={canvasOpen ? "Close canvas" : "Open canvas"}
              title={canvasOpen ? "Close canvas" : "Open canvas"} onClick={() => { setCanvasState(canvasOpen ? "closing" : "open"); }}>
              {Icon.canvas(16)}
            </button>
            {!isLabels && (
              <button className="pri icon-btn-sm"
                aria-label="Add agent" title="Add agent" onClick={() => setDialog("invite")}>
                {Icon.addAgent(16)}
              </button>
            )}
            {envOpen && (
              <EnvPopover
                code={code}
                env={env.data}
                projectId={env.data?.project_id ?? info?.project_id ?? null}
                isLabels={isLabels}
                onReload={async () => { await env.reload(); }}
                onClose={() => setEnvOpen(false)}
                onMembers={() => {
                  setEnvOpen(false);
                  if (isLabels) setHeaderPopover(activeAgents.length > 0 ? "providers" : "add");
                  else setDialog("members");
                }}
                onRoles={() => { setEnvOpen(false); onOpenRoles(); }}
              />
            )}
          </div>
        </div>, header
      )}
      <section ref={chatPane} className={canvasMounted ? "room split" : "room"} aria-label="Room"
        style={canvasMounted ? (canvasFull ? { display: "none" } : { flexBasis: chatWidth }) : undefined}>
        {lowMemory && (
          <div className="strip small" role="status" style={{ margin: "0 32px 8px" }}>
            Low memory ({lowMemory.free_percent}% free): Strix is not starting new turns. Running turns continue and messages are kept; agents wake again at {lowMemory.resume_percent}% free.
          </div>
        )}
        <Chat key={code} code={code} members={agents} handoffs={room.data?.handoffs ?? EMPTY_HANDOFFS} files={files.data ?? EMPTY_FILES}
          compact={canvasMounted} hasFolder={info ? !!info.folder : undefined} isLabels={isLabels}
          permissionMode={info ? {
            value: selectedMode, limits: modeLimits, saving: permissionModeSaving,
            notices: room.data?.permission_mode_notices,
            working: activeAgents.some((member) => member.status === "working"),
            error: permissionModeError ?? selectedModeError, onSelect: changePermissionMode,
            isSaving: isPermissionModeSaving,
          } : undefined}
          loadErrors={[
            ...(permissions.error ? [`Could not load permission requests: ${permissions.error}`] : []),
            ...(room.error ? [`Could not refresh the room: ${room.error}`] : []),
            ...(files.error ? [`Could not load files: ${files.error}`] : []),
          ]}
          permissions={permissions.data ?? EMPTY_PERMISSIONS} onPermissionDecided={handlePermissionDecided}
          onChatEvent={handleChatEvent}
          onOpenFile={setFile} onOpenPath={setLocalFile} onOpenCanvas={() => setCanvasState("open")} />
      </section>
      {canvasMounted && !canvasFull && <Splitter onResize={setChatWidth} />}
      {canvasMounted && (
        <CanvasPanel code={code} version={env.data?.canvas_version ?? 0} full={canvasFull}
          isLabels={isLabels} members={activeAgents} folder={info?.folder ?? null}
          onExpand={() => { if (canvasOpen) setCanvasFull(!canvasFull); }} onClose={() => { setCanvasState("closing"); }} />
      )}
      {!isLabels && dialog === "members" && (
        <Members code={code} members={agents} env={env.data} waitingPermissionIds={waitingPermissionIds}
          onClose={() => setDialog(null)} onMemberEvent={handleMemberEvent} />
      )}
      {!isLabels && dialog === "invite" && info && <AddAgent room={info} hasMaster={hasMaster} onClose={() => setDialog(null)} onAdded={() => void room.reload()} />}
      {file && <FileViewer file={file} onClose={() => setFile(null)} />}
      {localFile && <FileViewer local={localFile} onClose={() => setLocalFile(null)} />}
    </>
  );
}
