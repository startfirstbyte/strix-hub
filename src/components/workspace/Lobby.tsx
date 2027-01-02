import { useEffectEvent, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { useQuery } from "@tanstack/react-query";
import { hub, type RoomInfo, type RoomPermissionMode } from "../../lib/api";
import { Icon } from "../../lib/icons";
import { PROVIDERS } from "../../lib/providers";
import { describeFile, MAX_ATTACHMENT_BYTES, type PendingFile } from "./chat/useAttachments";
import { useFileDrop } from "./chat/useFileDrop";
import { loadNewRoomTask, saveNewRoomTask } from "./chatDrafts";
import AgentPicker from "./lobby/AgentPicker";
import FolderPicker, { recentFolders } from "./lobby/FolderPicker";
import LobbyFailureMessage, { fieldError } from "./lobby/LobbyFailureMessage";
import {
  completeNewRoom, finishOpening, newRoomDraft, pendingRoom, removeNewRoomFiles, subscribeNewRoomDraft,
  updateNewRoomDraft, type LobbyFailure, type NewRoomDraft, type NewRoomTarget,
} from "./lobby/newRoomDraft";
import { openRoom, type ResolvedTarget } from "./lobby/openRoom";
import TaskComposer from "./lobby/TaskComposer";
import TeamNotices from "./lobby/TeamNotices";
import { useFullAccessGrant, type FullAccessTarget } from "./lobby/useFullAccessGrant";
import { useRoomTeam } from "./lobby/useRoomTeam";
import WorktreeSwitch from "./lobby/WorktreeSwitch";
import PermissionModeMenu from "./PermissionModeMenu";

/** A file whose upload failed waits again before the next attempt. */
function toWaiting(file: PendingFile): PendingFile {
  if (file.status !== "error") return file;
  const { error: _previousError, ...details } = file;
  return { ...details, status: "waiting" };
}

function resolvedFolder(target: NewRoomTarget, recentFolder: string | null): string | null {
  switch (target.kind) {
    case "general":
      return null;
    case "folder":
      return target.path;
    case "default":
      return recentFolder;
    default: {
      const unknown: never = target;
      return unknown;
    }
  }
}

function grantTarget(isGeneral: boolean, cleanFolder: string | null): FullAccessTarget {
  return isGeneral ? { kind: "general" } : { kind: "folder", path: cleanFolder };
}

function writerLabels(team: { provider: string }[] | null) {
  return team?.map((row) => ({ label: PROVIDERS.find((meta) => meta.id === row.provider)?.title ?? row.provider }));
}

export default function Lobby({ onCreated, onOpenConnections, request }: {
  onCreated: (r: RoomInfo) => void;
  onOpenConnections: () => void;
  /** The navigation that opened the Lobby. A new object with a folder or general selects that target again. */
  request?: { folder?: string; worktree?: boolean; general?: boolean };
}) {
  // The setup outlives this screen; see newRoomDraft.
  const draft = useSyncExternalStore(subscribeNewRoomDraft, newRoomDraft);
  const { worktree, choice, files, failure, opening: busy } = draft;
  const [recentFolder] = useState(() => recentFolders()[0] ?? null);
  const isGeneral = draft.target.kind === "general";
  const folder = resolvedFolder(draft.target, recentFolder);
  const [task, setTask] = useState(loadNewRoomTask);
  const folderChip = useRef<HTMLButtonElement>(null);

  function setFailure(next: LobbyFailure | null) {
    updateNewRoomDraft({ failure: next });
  }

  function clearFailure(kind: LobbyFailure["kind"]) {
    updateNewRoomDraft((old) => (old.failure?.kind === kind ? { failure: null } : {}));
  }

  function selectFolder(old: NewRoomDraft, next: string, keptWorktree: boolean): Partial<NewRoomDraft> {
    return {
      target: { kind: "folder", path: next },
      worktree: keptWorktree,
      failure: old.failure?.kind === "folder" ? null : old.failure,
    };
  }

  function selectGeneral(old: NewRoomDraft): Partial<NewRoomDraft> {
    return {
      target: { kind: "general" },
      worktree: false,
      failure: old.failure?.kind === "folder" ? null : old.failure,
    };
  }

  function changeFolder(next: string) {
    // The switch was turned on for the folder it was shown beside.
    updateNewRoomDraft((old) => {
      const previous = resolvedFolder(old.target, recentFolder);
      return selectFolder(old, next, next === previous && old.worktree);
    });
  }

  // A project or General shortcut selects its target, over the one the user chose before leaving.
  const applyRequest = useEffectEvent((next: { folder?: string; worktree?: boolean; general?: boolean } | undefined) => {
    if (next?.general) {
      updateNewRoomDraft(selectGeneral);
      return;
    }
    const target = next?.folder;
    if (target) updateNewRoomDraft((old) => selectFolder(old, target, next.worktree ?? false));
  });
  useLayoutEffect(() => applyRequest(request), [request]);

  const { team, noneConnected, loadError, clis, labels, reload } = useRoomTeam(choice, isGeneral ? "general" : "project");
  const cleanFolder = folder?.trim() || null;
  const worktreeQuery = useQuery({
    queryKey: ["folderWorktree", cleanFolder],
    queryFn: () => hub.folderWorktree(cleanFolder ?? ""),
    enabled: !isGeneral && cleanFolder !== null,
    retry: false,
    // Another room can start or finish writing while this screen is open.
    refetchInterval: 5000,
  });
  // Kept while the Hub has not answered yet: a quick Enter must not open the room in the project folder.
  const useWorktree = !isGeneral && worktree && worktreeQuery.data?.available !== false;

  const access = useFullAccessGrant(grantTarget(isGeneral, cleanFolder), team);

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
    let resolvedTarget: ResolvedTarget;
    if (isGeneral) {
      resolvedTarget = { kind: "general" };
    } else if (cleanFolder) {
      resolvedTarget = { kind: "folder", path: cleanFolder };
    } else {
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
    if (overrides.mode === "auto") access.clear();
    removeNewRoomFiles(new Set(overrides.leaveOut));
    const attempt = newRoomDraft().files.map(toWaiting);
    updateNewRoomDraft({ files: attempt });
    // Results go to the draft, so they are kept when the user leaves the screen meanwhile.
    try {
      const result = await openRoom(pendingRoom, {
        target: resolvedTarget,
        team,
        mode: overrides.mode ?? access.mode,
        worktree: useWorktree,
        task,
        files: attempt,
      });
      if ("room" in result) {
        saveNewRoomTask("");
        // Before the folder and team reset below, which must not read as a change to a confirmed grant.
        access.clear();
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
          <TaskComposer
            task={task}
            files={files}
            busy={busy}
            canOpen={Boolean(team) && !noneConnected}
            onTask={(next) => {
              setTask(next);
              saveNewRoomTask(next);
            }}
            onAddFiles={addFiles}
            onRemoveFile={removeFile}
            onOpen={() => void open()}
          />
          <div className="setup-row setup-context">
            <FolderPicker
              general={isGeneral}
              folder={folder}
              busy={busy}
              onSelect={changeFolder}
              onSelectGeneral={() => updateNewRoomDraft(selectGeneral)}
              onError={(detail) => setFailure({ kind: "notice", title: "The folder dialog could not be opened", detail })}
              {...fieldError(failure, "folder")}
              chipRef={folderChip}
            />
            <div className="setup-actions">
              <AgentPicker
                team={team}
                clis={clis}
                labels={labels}
                loadFailed={Boolean(loadError)}
                busy={busy}
                {...fieldError(failure, "agents")}
                onChange={(next) => {
                  updateNewRoomDraft({ choice: next });
                  if (next.providers.length > 0) clearFailure("agents");
                }}
                onOpenConnections={onOpenConnections}
              />
              <PermissionModeMenu
                value={access.mode}
                fullAccessWriters={writerLabels(team)}
                newRoomGeneral={isGeneral}
                newRoomFolder={isGeneral ? undefined : cleanFolder}
                disabled={busy}
                saving={false}
                working={busy}
                error={null}
                onSelect={access.clear}
                onGrantFullAccess={access.confirm}
              />
            </div>
          </div>
          {!isGeneral && (
            <WorktreeSwitch found={worktreeQuery.data} on={useWorktree} busy={busy} onChange={(on) => updateNewRoomDraft({ worktree: on })} />
          )}
        </div>
        {failure && (
          <LobbyFailureMessage
            failure={failure}
            granted={access.granted}
            onRetry={() => void open()}
            onOpenInAuto={() => void open({ mode: "auto" })}
            onLeaveOut={(leaveOut) => void open({ leaveOut })}
            onDismiss={() => setFailure(null)}
          />
        )}
        {access.accessReset && (
          <p role="status" className="small muted">Permission is back to Auto because the folder or the agents changed.</p>
        )}
        <TeamNotices noneConnected={noneConnected} loadError={loadError} onOpenConnections={onOpenConnections} onReload={reload} />
      </div>
    </section>
  );
}
