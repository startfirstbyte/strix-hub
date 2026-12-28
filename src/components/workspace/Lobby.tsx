import { useEffectEvent, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { hub, type Provider, type RoomInfo, type RoomPermissionMode } from "../../lib/api";
import { Icon } from "../../lib/icons";
import { indexProviders, PROVIDERS } from "../../lib/providers";
import { labelListOptions } from "../../stores/libraryQueries";
import { providerCatalogOptions } from "../../stores/providerCatalog";
import AttachmentStrip from "./chat/AttachmentStrip";
import { describeFile, filesFromPaste, MAX_ATTACHMENT_BYTES, type PendingFile } from "./chat/useAttachments";
import { useFileDrop } from "./chat/useFileDrop";
import { loadNewRoomTask, saveNewRoomTask } from "./chatDrafts";
import AgentPicker from "./lobby/AgentPicker";
import FolderPicker, { recentFolders } from "./lobby/FolderPicker";
import {
  completeNewRoom, finishOpening, newRoomDraft, pendingRoom, removeNewRoomFiles, subscribeNewRoomDraft,
  updateNewRoomDraft, type LobbyFailure, type NewRoomDraft,
} from "./lobby/newRoomDraft";
import { openRoom } from "./lobby/openRoom";
import { connected, resolveRoomProviders } from "./lobby/roomProviders";
import WorktreeSwitch from "./lobby/WorktreeSwitch";
import PermissionModeMenu from "./PermissionModeMenu";

/** A file whose upload failed waits again before the next attempt. */
function toWaiting(file: PendingFile): PendingFile {
  if (file.status !== "error") return file;
  const { error: _previousError, ...details } = file;
  return { ...details, status: "waiting" };
}

function Notice({ title, err = true, actions, children }: {
  title: string;
  err?: boolean;
  actions: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className={err ? "notice err" : "notice"} role="alert">
      {Icon.warning(18)}
      <div className="notice-body">
        <div>
          <strong>{title}</strong>
          <p className="small setup-notice-text">{children}</p>
        </div>
        <div className="notice-actions">{actions}</div>
      </div>
    </div>
  );
}

export default function Lobby({ onCreated, onOpenConnections, request }: {
  onCreated: (r: RoomInfo) => void;
  onOpenConnections: () => void;
  /** The navigation that opened the Lobby. A new object with a folder selects that folder again. */
  request?: { folder?: string; worktree?: boolean };
}) {
  // The setup outlives this screen; see newRoomDraft.
  const draft = useSyncExternalStore(subscribeNewRoomDraft, newRoomDraft);
  const { worktree, choice, files, failure, opening: busy } = draft;
  const [recentFolder] = useState(() => recentFolders()[0] ?? null);
  const folder = draft.folder ?? recentFolder;
  const [task, setTask] = useState(loadNewRoomTask);
  // Full access is confirmed for one folder and named writers. Null means Auto.
  const [grant, setGrant] = useState<{ folder: string | null; writers: Provider[] } | null>(null);
  const [accessReset, setAccessReset] = useState(false);
  const folderChip = useRef<HTMLButtonElement>(null);
  const fileInput = useRef<HTMLInputElement>(null);

  function setFailure(next: LobbyFailure | null) {
    updateNewRoomDraft({ failure: next });
  }

  function clearFailure(kind: LobbyFailure["kind"]) {
    updateNewRoomDraft((old) => (old.failure?.kind === kind ? { failure: null } : {}));
  }

  function selectFolder(old: NewRoomDraft, next: string, keptWorktree: boolean): Partial<NewRoomDraft> {
    return { folder: next, worktree: keptWorktree, failure: old.failure?.kind === "folder" ? null : old.failure };
  }

  function changeFolder(next: string) {
    // The switch was turned on for the folder it was shown beside.
    updateNewRoomDraft((old) => selectFolder(old, next, next === (old.folder ?? recentFolder) && old.worktree));
  }

  // A project shortcut selects its folder, over the one the user chose before leaving.
  const applyRequest = useEffectEvent((next: { folder?: string; worktree?: boolean } | undefined) => {
    const target = next?.folder;
    if (target) updateNewRoomDraft((old) => selectFolder(old, target, next.worktree ?? false));
  });
  useLayoutEffect(() => applyRequest(request), [request]);

  // The team is read fresh for each visit, so it follows the last room and what is connected now.
  const defaultsQuery = useQuery({
    queryKey: ["roomDefaults"],
    queryFn: hub.roomDefaults,
    retry: false,
    refetchOnMount: "always",
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });
  const catalogQuery = useQuery({ ...providerCatalogOptions, refetchOnMount: "always", select: indexProviders });
  const labelsQuery = useQuery({ ...labelListOptions, retry: false, refetchOnMount: "always" });
  const queries = [defaultsQuery, catalogQuery, labelsQuery];
  const ready = queries.every((query) => query.isSuccess && query.isFetchedAfterMount && !query.isFetching);
  const loadError = queries.find((query) => query.isError && !query.isFetching)?.error;

  const team = useMemo(
    () =>
      ready && defaultsQuery.data && catalogQuery.data && labelsQuery.data
        ? resolveRoomProviders(defaultsQuery.data, catalogQuery.data, labelsQuery.data, choice ?? undefined)
        : null,
    [ready, defaultsQuery.data, catalogQuery.data, labelsQuery.data, choice],
  );
  const noneConnected = team !== null && !PROVIDERS.some(({ id }) => connected(catalogQuery.data?.[id]));
  const cleanFolder = folder?.trim() || null;
  const worktreeQuery = useQuery({
    queryKey: ["folderWorktree", cleanFolder],
    queryFn: () => hub.folderWorktree(cleanFolder ?? ""),
    enabled: cleanFolder !== null,
    retry: false,
    // Another room can start or finish writing while this screen is open.
    refetchInterval: 5000,
  });
  // Kept while the Hub has not answered yet: a quick Enter must not open the room in the project folder.
  const useWorktree = worktree && worktreeQuery.data?.available !== false;

  // A new folder or a new writer was not part of the confirmation, so it goes back to Auto.
  if (grant) {
    const writers = team?.map((row) => row.provider);
    if (grant.folder !== cleanFolder || writers?.some((id) => !grant.writers.includes(id))) {
      setGrant(null);
      setAccessReset(true);
    } else if (writers && grant.writers.some((id) => !writers.includes(id))) {
      setGrant({ ...grant, writers });
    }
  }
  const mode: RoomPermissionMode = grant ? "full_access" : "auto";

  function addFiles(list: File[], fromPaste = false) {
    if (newRoomDraft().opening || !list.length) return;
    const tooLarge = list.filter((file) => file.size > MAX_ATTACHMENT_BYTES);
    if (tooLarge.length > 0) {
      setFailure(tooLarge.length === 1
        ? { kind: "notice", title: `"${tooLarge[0].name || "file"}" is over 25 MB`, detail: "It was not added." }
        : { kind: "notice", title: `${tooLarge.length} files are over 25 MB`, detail: "They were not added." });
    }
    const added = list
      .filter((file) => file.size <= MAX_ATTACHMENT_BYTES)
      .map((file, index): PendingFile => ({ ...describeFile(file, index, fromPaste), status: "waiting" }));
    updateNewRoomDraft((old) => ({ files: [...old.files, ...added] }));
  }
  const { dragging, dragProps } = useFileDrop(addFiles);

  function removeFile(localId: string) {
    removeNewRoomFiles(new Set([localId]));
  }

  /** `leaveOut` holds the local IDs of files the user chose not to send. */
  async function open(overrides: { mode?: RoomPermissionMode; leaveOut?: string[] } = {}) {
    if (newRoomDraft().opening || noneConnected) return;
    if (!cleanFolder) {
      setFailure({ kind: "folder" });
      folderChip.current?.focus();
      return;
    }
    if (!team) return;
    if (team.length === 0) {
      setFailure({ kind: "agents" });
      return;
    }
    updateNewRoomDraft({ opening: true, failure: null });
    if (overrides.mode === "auto") setGrant(null);
    removeNewRoomFiles(new Set(overrides.leaveOut));
    const attempt = newRoomDraft().files.map(toWaiting);
    updateNewRoomDraft({ files: attempt });
    // Results go to the draft, so they are kept when the user leaves the screen meanwhile.
    try {
      const result = await openRoom(pendingRoom, {
        folder: cleanFolder,
        team,
        mode: overrides.mode ?? mode,
        worktree: useWorktree,
        task,
        files: attempt,
      });
      if ("room" in result) {
        saveNewRoomTask("");
        // Before the folder and team reset below, which must not read as a change to a confirmed grant.
        setGrant(null);
        completeNewRoom(attempt);
        onCreated(result.room);
        return;
      }
      const { failure: next } = result;
      setFailure(next);
      if (next.kind === "uploads") {
        updateNewRoomDraft((old) => ({
          files: old.files.map((file): PendingFile => {
            const failed = next.failed.find((item) => item.localId === file.localId);
            return failed ? { ...file, status: "error", error: failed.error } : file;
          }),
        }));
      }
    } catch (e) {
      setFailure({ kind: "other", title: "The room could not be opened", detail: String(e) });
    } finally {
      finishOpening();
    }
  }

  const retryButton = (
    <button type="button" className="btn-sm" onClick={() => void open()}>
      Try again
    </button>
  );

  function renderFailure(current: LobbyFailure) {
    switch (current.kind) {
      case "folder":
        return (
          <p className="field-error" id="folder-error" role="alert">
            {Icon.warning(14)}Choose a project folder first. The agents read and edit files there.
          </p>
        );
      case "agents":
        return (
          <p className="field-error" id="agents-error" role="alert">
            {Icon.warning(14)}Choose at least one agent.
          </p>
        );
      case "uploads": {
        const one = current.failed.length === 1;
        return (
          <Notice
            title={one ? `"${current.failed[0].name}" could not be uploaded` : `${current.failed.length} files could not be uploaded`}
            actions={
              <>
                {retryButton}
                <button type="button" className="btn-sm" onClick={() => void open({ leaveOut: current.failed.map((file) => file.localId) })}>
                  {one ? "Open without it" : "Open without them"}
                </button>
              </>
            }
          >
            Nothing was sent. Your task and files are still here, so you can try again.
          </Notice>
        );
      }
      case "grant":
        return (
          <Notice
            title="Full access could not be turned on"
            actions={
              <>
                {/* The confirmation is not kept after leaving the screen, so only Auto is left then. */}
                {grant && retryButton}
                <button type="button" className="btn-sm" onClick={() => void open({ mode: "auto" })}>
                  Open in Auto
                </button>
              </>
            }
          >
            Nothing was sent. {current.detail}
          </Notice>
        );
      case "other":
        return <Notice title={current.title} actions={retryButton}>{current.detail}</Notice>;
      case "notice":
        return (
          <Notice
            title={current.title}
            actions={
              <button type="button" className="btn-sm" onClick={() => setFailure(null)}>
                Dismiss
              </button>
            }
          >
            {current.detail}
          </Notice>
        );
      default: {
        const unknown: never = current;
        return unknown;
      }
    }
  }

  return (
    <section className="lobby" {...dragProps}>
      {dragging && (
        <div className="drop-overlay" aria-hidden="true">
          <div className="drop-box">
            {Icon.paperclip(24)}
            <span>Drop files or images here to attach</span>
          </div>
        </div>
      )}
      <div className="composer-big">
        <h1>What should the agents work on?</h1>
        <div className="setup-group">
          <div className="composer-box setup-box is-raised">
            <textarea
              aria-label="Task"
              autoFocus
              placeholder="Describe the task, e.g. add Apple Pay with regression tests"
              value={task}
              disabled={busy}
              onChange={(e) => {
                setTask(e.target.value);
                saveNewRoomTask(e.target.value);
              }}
              onPaste={(e) => addFiles(filesFromPaste(e), true)}
              onKeyDown={(e) => {
                if (e.key !== "Enter" || e.shiftKey || e.nativeEvent.isComposing) return;
                e.preventDefault();
                // Enter opens a room only for a task; the button still opens an empty one.
                if (!task.trim() && files.length === 0) return;
                void open();
              }}
            />
            <AttachmentStrip pending={files} sending={busy} onRetry={() => void open()} onRemove={removeFile} />
            <div className="setup-row">
              {/* No menu as in chat: linking project files needs a room, which does not exist yet. */}
              <input
                ref={fileInput}
                type="file"
                multiple
                className="sr"
                tabIndex={-1}
                onChange={(e) => {
                  addFiles(Array.from(e.target.files ?? []));
                  e.target.value = "";
                }}
              />
              <button
                type="button"
                className="composer-attach"
                aria-label="Attach files"
                title="Attach files (or paste/drop)"
                disabled={busy}
                onClick={() => fileInput.current?.click()}
              >
                {Icon.plus(16)}
              </button>
              <span className="setup-actions">
                <button
                  type="button"
                  className="pri"
                  title="Open room (Enter). Shift+Enter adds a line."
                  disabled={busy || !team || noneConnected}
                  onClick={() => void open()}
                >
                  {busy ? "Opening…" : "Open room"}
                  {Icon.arrowUp(16)}
                </button>
              </span>
            </div>
          </div>
          <div className="setup-row setup-context">
            <FolderPicker
              folder={folder}
              busy={busy}
              onSelect={changeFolder}
              onError={(detail) => setFailure({ kind: "notice", title: "The folder dialog could not be opened", detail })}
              invalid={failure?.kind === "folder"}
              describedBy={failure?.kind === "folder" ? "folder-error" : undefined}
              chipRef={folderChip}
            />
            <div className="setup-actions">
              <AgentPicker
                team={team}
                clis={catalogQuery.data}
                labels={labelsQuery.data}
                loadFailed={Boolean(loadError)}
                busy={busy}
                invalid={failure?.kind === "agents"}
                describedBy={failure?.kind === "agents" ? "agents-error" : undefined}
                onChange={(next) => {
                  updateNewRoomDraft({ choice: next });
                  if (next.providers.length > 0) clearFailure("agents");
                }}
                onOpenConnections={onOpenConnections}
              />
              <PermissionModeMenu
                value={mode}
                fullAccessWriters={team?.map((row) => ({ label: PROVIDERS.find((meta) => meta.id === row.provider)?.title ?? row.provider }))}
                newRoomFolder={cleanFolder}
                disabled={busy}
                saving={false}
                working={busy}
                error={null}
                onSelect={() => setGrant(null)}
                onGrantFullAccess={() => {
                  setGrant({ folder: cleanFolder, writers: team?.map((row) => row.provider) ?? [] });
                  setAccessReset(false);
                }}
              />
            </div>
          </div>
          <WorktreeSwitch found={worktreeQuery.data} on={useWorktree} busy={busy} onChange={(on) => updateNewRoomDraft({ worktree: on })} />
        </div>
        {failure && renderFailure(failure)}
        {accessReset && (
          <p role="status" className="small muted">Permission is back to Auto because the folder or the agents changed.</p>
        )}
        {noneConnected && (
          <Notice
            title="No agent is signed in"
            err={false}
            actions={
              <button type="button" className="btn-sm" onClick={onOpenConnections}>
                Open Connections
              </button>
            }
          >
            Sign in to Claude, Codex or Antigravity to open a room. Your task stays here.
          </Notice>
        )}
        {loadError && (
          <Notice
            title="Strix could not load your agents"
            actions={
              <>
                <button type="button" className="btn-sm" onClick={() => queries.forEach((query) => void query.refetch())}>
                  Try again
                </button>
                <details className="setup-details">
                  <summary>Technical details</summary>
                  <p className="small">{String(loadError)}</p>
                </details>
              </>
            }
          >
            Your task is safe.
          </Notice>
        )}
      </div>
    </section>
  );
}
