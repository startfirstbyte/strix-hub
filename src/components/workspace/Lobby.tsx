import { useEffect, useMemo, useRef, useState, type ClipboardEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { hub, type RoomInfo } from "../../lib/api";
import { MAX_ATTACHMENT_BYTES } from "./chat/useAttachments";
import { Icon } from "../../lib/icons";
import { indexProviders, PROVIDERS } from "../../lib/providers";
import { labelListOptions } from "../../stores/libraryQueries";
import { providerCatalogOptions } from "../../stores/providerCatalog";
import { saveDraft } from "./chatDrafts";
import FolderPicker, { recentFolders, rememberFolder } from "./lobby/FolderPicker";
import { resolveRoomProviders } from "./lobby/roomProviders";
import { PERMISSION_MODES } from "./PermissionModeMenu";

export default function Lobby({ onCreated, request }: {
  onCreated: (r: RoomInfo) => void;
  /** The navigation that opened the Lobby. A new object with a folder selects that folder again. */
  request?: { folder?: string };
}) {
  const [folder, setFolder] = useState<string | null>(() => request?.folder ?? recentFolders()[0] ?? null);
  const [appliedRequest, setAppliedRequest] = useState(request);
  const [task, setTask] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [permissionMode, setPermissionMode] = useState<"auto" | "full_access">("auto");
  // Pasted images wait here: a room has to exist before a file can be uploaded to it.
  const [files, setFiles] = useState<{ id: string; file: File; url: string }[]>([]);
  const filesRef = useRef(files);
  useEffect(() => {
    filesRef.current = files;
  }, [files]);
  useEffect(() => () => filesRef.current.forEach((f) => URL.revokeObjectURL(f.url)), []);
  // A failed send keeps the room and the uploads, so a retry does not create a second room or upload twice.
  const pendingRoom = useRef<{ room: RoomInfo; uploaded: Map<string, number>; granted: boolean } | null>(null);

  function onPaste(e: ClipboardEvent<HTMLTextAreaElement>) {
    const pasted = Array.from(e.clipboardData?.files ?? []).filter((f) => f.type.startsWith("image/"));
    if (!pasted.length) return;
    if (!e.clipboardData.getData("text/plain")) e.preventDefault();
    const images = pasted.filter((f) => f.size <= MAX_ATTACHMENT_BYTES);
    if (images.length < pasted.length) setError("An image over 25 MB was not added.");
    setFiles((old) => [
      ...old,
      ...images.map((file) => ({ id: `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`, file, url: URL.createObjectURL(file) })),
    ]);
  }

  function removeFile(id: string) {
    filesRef.current.filter((f) => f.id === id).forEach((f) => URL.revokeObjectURL(f.url));
    setFiles((old) => old.filter((f) => f.id !== id));
  }

  async function toBase64(file: File): Promise<string> {
    const url = await new Promise<string>((resolve, reject) => {
      const r = new FileReader();
      r.onload = () => resolve(String(r.result));
      r.onerror = () => reject(r.error);
      r.readAsDataURL(file);
    });
    return url.slice(url.indexOf(",") + 1);
  }

  // Adjusted during render, so a second project shortcut selects its folder.
  if (request !== appliedRequest) {
    setAppliedRequest(request);
    if (request?.folder) setFolder(request.folder);
  }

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
        ? resolveRoomProviders(defaultsQuery.data, catalogQuery.data, labelsQuery.data)
        : null,
    [ready, defaultsQuery.data, catalogQuery.data, labelsQuery.data],
  );

  const cleanFolder = folder?.trim() || null;
  const canCreate = Boolean(team && team.length > 0 && cleanFolder && !busy);

  async function create() {
    if (!canCreate || !team || !cleanFolder) return;
    setBusy(true);
    setError(null);
    try {
      if (!pendingRoom.current) {
        const created = await hub.createLabelsRoom(cleanFolder, team);
        rememberFolder(cleanFolder);
        pendingRoom.current = { room: created, uploaded: new Map(), granted: false };
      }
      const pending = pendingRoom.current;
      if (permissionMode === "full_access" && !pending.granted) {
        // A failed grant leaves the room in Auto, which its permission menu shows; the room still opens.
        await hub.setPermissionMode(pending.room.code, "full_access", { confirmFullAccess: true }).catch(() => undefined);
        pending.granted = true;
      }
      const { room, uploaded } = pending;
      const text = task.trim();
      // Upload one at a time; an upload that fails stops here and the images stay in the Lobby for a retry.
      for (const [i, f] of files.entries()) {
        if (uploaded.has(f.id)) continue;
        const ext = f.file.type.split("/")[1]?.replace("svg+xml", "svg") || "png";
        const up = await hub.uploadFile(room.code, `pasted-${Date.now()}-${i + 1}.${ext}`, f.file.type, await toBase64(f.file));
        uploaded.set(f.id, up.id);
      }
      const ids = files.map((f) => uploaded.get(f.id)).filter((id): id is number => id !== undefined);
      if (ids.length > 0) await hub.say(room.code, text, ids);
      // Without images, a task that could not be sent waits in the room's composer.
      else if (text) await hub.say(room.code, text).catch(() => saveDraft(room.code, text));
      pendingRoom.current = null;
      onCreated(room);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  const status = loadError
    ? { text: String(loadError), err: true }
    : !team
      ? { text: "Loading…", err: false }
      : team.length === 0
        ? { text: "No provider is connected. Open Connections to sign in.", err: true }
        : null;

  return (
    <section className="lobby">
      <div className="composer-big">
        <h1 style={{ textAlign: "center" }}>What should the agents work on?</h1>
        <div className="composer-box">
          <textarea
            aria-label="Task"
            placeholder="Describe the task, e.g. add Apple Pay with regression tests"
            value={task}
            disabled={busy}
            onChange={(e) => setTask(e.target.value)}
            onPaste={onPaste}
            onKeyDown={(e) => {
              if (e.key !== "Enter" || e.shiftKey || e.nativeEvent.isComposing) return;
              e.preventDefault();
              // Enter opens a room only for a task; the button still opens an empty one.
              if (!task.trim() && files.length === 0) return;
              void create();
            }}
          />
          {files.length > 0 && (
            <div className="lobby-files" aria-label="Pasted images">
              {files.map((f) => (
                <span key={f.id} className="lobby-file">
                  <img src={f.url} alt="" />
                  <button type="button" aria-label="Remove image" disabled={busy} onClick={() => removeFile(f.id)}>×</button>
                </span>
              ))}
            </div>
          )}
          <div className="row" style={{ gap: 4 }}>
            <FolderPicker folder={folder} busy={busy} onSelect={setFolder} onError={setError} />
            <div className="lobby-permission" role="radiogroup" aria-label="Permission mode">
              {PERMISSION_MODES.map((mode) => (
                <button key={mode.value} type="button" role="radio" className="lobby-permission-option" data-mode={mode.value}
                  aria-checked={permissionMode === mode.value} title={mode.description} disabled={busy}
                  onClick={() => setPermissionMode(mode.value)}>
                  {mode.value === "full_access" ? Icon.shield(12) : null}{mode.label}
                </button>
              ))}
            </div>
            <span className="small muted grow" style={{ paddingLeft: 6 }}>
              {team && team.length > 0 ? `With ${team.map((p) => PROVIDERS.find((meta) => meta.id === p.provider)?.title).join(", ")}` : ""}
            </span>
            <button type="button" className="pri icon-btn" aria-label="Open room" disabled={!canCreate} onClick={() => void create()}>
              {Icon.arrowUp(18)}
            </button>
          </div>
        </div>
        {permissionMode === "full_access" && (
          <p className="small muted" role="note" style={{ margin: 0 }}>
            Full access lasts until you revoke it or Strix restarts.
          </p>
        )}
        {status && (
          <p className={status.err ? "small err" : "small muted"} role={status.err ? "alert" : "status"} style={{ margin: 0 }}>
            {status.text}
          </p>
        )}
        {loadError && (
          <div>
            <button type="button" className="btn small" onClick={() => queries.forEach((query) => void query.refetch())}>
              Retry
            </button>
          </div>
        )}
        {error && <p className="small err" role="alert" style={{ margin: 0 }}>{error}</p>}
        <p className="small muted" style={{ margin: 0, textAlign: "center" }}>
          Press Enter to create the room. Add agents from inside the room when you need them.
        </p>
      </div>
    </section>
  );
}
