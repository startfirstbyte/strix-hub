import { useEffect, useRef, useState, type ClipboardEvent, type DragEvent } from "react";
import {
  hub, roleColor, timeOf,
  type Attachment, type Handoff, type Member, type Message, type PermissionDecision, type PermissionRequest,
} from "../../lib/api";
import { Icon } from "../../lib/icons";
import AgentActivity from "./AgentActivity";
import AgentMessage from "./AgentMessage";
import type { FileRef } from "../../lib/reply";

const MAX_ATTACHMENT_BYTES = 25 * 1024 * 1024;
const IMAGE_CACHE = new Map<number, string>();
// Giới hạn theo dung lượng chứ không theo số ảnh: một ảnh gốc có thể tới 25 MB.
const IMAGE_CACHE_CHARS = 48 * 1024 * 1024;
let imageCacheSize = 0;

function cacheImage(id: number, url: string) {
  if (IMAGE_CACHE.has(id) || url.length > IMAGE_CACHE_CHARS) return;
  for (const [oldId, old] of IMAGE_CACHE) {
    if (imageCacheSize + url.length <= IMAGE_CACHE_CHARS) break;
    IMAGE_CACHE.delete(oldId);
    imageCacheSize -= old.length;
  }
  IMAGE_CACHE.set(id, url);
  imageCacheSize += url.length;
}

interface PendingFile {
  localId: string;
  file: File;
  name: string;
  mime: string;
  bytes: number;
  previewUrl: string | null;
  status: "uploading" | "ready" | "error";
  attachment?: Attachment;
  error?: string;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(bytes < 10 * 1024 ? 1 : 0)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function fileToBase64(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const res = typeof reader.result === "string" ? reader.result : "";
      const comma = res.indexOf(",");
      resolve(comma >= 0 ? res.slice(comma + 1) : "");
    };
    reader.onerror = () => reject(reader.error ?? new Error("Could not read file"));
    reader.readAsDataURL(file);
  });
}

/** Ảnh do clipboard tự sinh (ảnh chụp màn hình, bản vẽ lại vùng chữ đã chép), không phải file thật. */
function isClipboardRender(file: File): boolean {
  return file.type.startsWith("image/") && ["", "image.png", "blob"].includes(file.name?.trim() ?? "");
}

function normalizePastedName(file: File, index: number): string {
  const raw = file.name?.trim();
  if (raw && raw !== "image.png" && raw !== "blob") return raw;
  const extMap: Record<string, string> = {
    "image/png": "png",
    "image/jpeg": "jpg",
    "image/gif": "gif",
    "image/webp": "webp",
    "image/svg+xml": "svg",
  };
  const ext = extMap[file.type] ?? "png";
  const stamp = new Date().toISOString().replace(/[:.]/g, "-").slice(0, 19);
  return index > 0 ? `pasted-${stamp}-${index + 1}.${ext}` : `pasted-${stamp}.${ext}`;
}

/** Ảnh thu nhỏ inline trong bong bóng chat; cache data URL theo attachment id để tránh giật khi poll. */
function AttachmentImage({ file }: { file: Attachment }) {
  const [src, setSrc] = useState<string | null>(() => IMAGE_CACHE.get(file.id) ?? null);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    const cached = IMAGE_CACHE.get(file.id);
    if (cached) {
      setSrc(cached);
      return;
    }
    let alive = true;
    hub.file(file.id)
      .then((res) => {
        if (!alive) return;
        if (res.data_url) {
          cacheImage(file.id, res.data_url);
          setSrc(res.data_url);
        } else {
          setFailed(true);
        }
      })
      .catch(() => {
        if (alive) setFailed(true);
      });
    return () => { alive = false; };
  }, [file.id]);

  if (failed) {
    return (
      <span className="msg-img-fallback">
        {Icon.image(18)}
        <span>{file.name}</span>
      </span>
    );
  }
  if (!src) {
    return <span className="msg-img-loading small muted">Loading image…</span>;
  }
  return <img src={src} alt={file.name} />;
}

/** Gom file từ tin nhắn và danh sách files của phòng, khử trùng theo id. */
function attachmentsOf(m: Message, roomFiles: Attachment[]): Attachment[] {
  const map = new Map<number, Attachment>();
  for (const f of m.attachments ?? []) map.set(f.id, f);
  for (const f of roomFiles) {
    if (f.message_id === m.id && !map.has(f.id)) map.set(f.id, f);
  }
  return [...map.values()].sort((a, b) => a.id - b.id);
}

function MessageAttachments({ items, onOpen }: { items: Attachment[]; onOpen: (f: Attachment) => void }) {
  if (!items.length) return null;
  const images = items.filter((f) => f.mime.startsWith("image/"));
  const others = items.filter((f) => !f.mime.startsWith("image/"));

  return (
    <div className="msg-attachments">
      {images.length === 1 && (
        <button type="button" className="msg-img-btn single" title={`${images[0].name} (${formatBytes(images[0].bytes)})`}
          onClick={() => onOpen(images[0])}>
          <AttachmentImage file={images[0]} />
          <span className="msg-img-cap">{images[0].name}</span>
        </button>
      )}
      {images.length > 1 && (
        <div className="msg-img-grid">
          {images.map((img) => (
            <button key={img.id} type="button" className="msg-img-btn" title={`${img.name} (${formatBytes(img.bytes)})`}
              onClick={() => onOpen(img)}>
              <AttachmentImage file={img} />
            </button>
          ))}
        </div>
      )}
      {others.map((f) => (
        <button key={f.id} type="button" className="card-file" onClick={() => onOpen(f)}>
          <span style={{ color: "var(--ink-2)" }}>{Icon.file(18)}</span>
          <span className="grow">
            <span style={{ display: "block", fontWeight: 500 }}>{f.name}</span>
            <span className="small muted">{formatBytes(f.bytes)} · {f.path}</span>
          </span>
        </button>
      ))}
    </div>
  );
}

type Item =
  | { kind: "msg"; at: number; key: string; m: Message }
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
  members: Member[];
  handoffs: Handoff[];
  files: Attachment[];
  compact?: boolean;
  hasFolder?: boolean;
  onChanged: () => void;
  onOpenFile: (f: Attachment) => void;
  /** Bấm file chip trong tin của agent: xem nội dung file trên máy. */
  onOpenPath: (f: FileRef) => void;
}) {
  const { code } = props;
  const [messages, setMessages] = useState<Message[]>([]);
  const [perms, setPerms] = useState<PermissionRequest[]>([]);
  const [text, setText] = useState(() => loadDraft(code));
  const [pending, setPending] = useState<PendingFile[]>([]);
  const [dragging, setDragging] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  const lastId = useRef(0);
  const bottom = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const scroller = useRef<HTMLDivElement>(null);
  const timeline = useRef<HTMLDivElement>(null);
  const fileInput = useRef<HTMLInputElement>(null);
  const dragDepth = useRef(0);
  const pendingRef = useRef<PendingFile[]>([]);
  pendingRef.current = pending;
  // Theo localId, không chờ React vẽ lại: bản đã tải lên mà chưa gửi, và chip người dùng đã bỏ.
  const uploadedIds = useRef(new Map<string, number>());
  const removedIds = useRef(new Set<string>());
  const mounted = useRef(true);

  // Đổi phòng mà Chat không bị dựng lại: lấy nháp của phòng mới và dọn file đang chờ cũ.
  const draftFor = useRef(code);
  useEffect(() => {
    if (draftFor.current === code) return;
    discardAll(draftFor.current);
    draftFor.current = code;
    setText(loadDraft(code));
    setPending((old) => {
      old.forEach((p) => { if (p.previewUrl) URL.revokeObjectURL(p.previewUrl); });
      return [];
    });
    setError(null);
    setDragging(false);
    dragDepth.current = 0;
  }, [code]);

  // Rời phòng (Room có `key={code}` nên Chat bị tháo): bỏ luôn các file chưa gửi.
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      // StrictMode và Fast Refresh chạy lại effect ngay sau cleanup: chỉ dọn khi đã tháo thật.
      queueMicrotask(() => {
        if (mounted.current) return;
        pendingRef.current.forEach((p) => { if (p.previewUrl) URL.revokeObjectURL(p.previewUrl); });
        discardAll(draftFor.current);
      });
    };
  }, []);

  const latest = useRef(text);
  latest.current = text;
  function edit(value: string) {
    latest.current = value;
    setText(value);
    saveDraft(code, value);
  }

  /** Xoá bản đã tải lên của chip bị bỏ; không xoá được thì file chỉ nằm lại trong `.strix/files/`. */
  function discardUpload(roomCode: string, id: number) {
    hub.deleteFile(roomCode, id).then(props.onChanged).catch(() => {});
  }

  function discardAll(roomCode: string) {
    uploadedIds.current.forEach((id) => discardUpload(roomCode, id));
    uploadedIds.current.clear();
  }

  async function uploadItem(item: PendingFile, roomCode: string) {
    try {
      const b64 = await fileToBase64(item.file);
      const uploaded = await hub.uploadFile(roomCode, item.name, item.mime, b64);
      // Chip bị bỏ, hoặc đã rời phòng, trong lúc đang tải: xoá luôn bản vừa lưu.
      if (removedIds.current.has(item.localId) || !mounted.current || draftFor.current !== roomCode) {
        discardUpload(roomCode, uploaded.id);
        return;
      }
      uploadedIds.current.set(item.localId, uploaded.id);
      setPending((list) => list.map((p) => (p.localId === item.localId
        ? { ...p, status: "ready", attachment: uploaded, error: undefined }
        : p)));
    } catch (e) {
      if (draftFor.current !== roomCode) return;
      setPending((list) => list.map((p) => (p.localId === item.localId
        ? { ...p, status: "error", error: String(e) }
        : p)));
    }
  }

  function addFiles(files: File[], fromPaste = false) {
    if (!files.length) return;
    if (props.hasFolder === false) {
      setError("Room has no project folder yet; choose a folder to attach files.");
      return;
    }
    setError(null);
    const roomCode = code;
    const next: PendingFile[] = files.map((file, idx) => {
      const name = fromPaste ? normalizePastedName(file, idx) : (file.name || "file");
      const mime = file.type || "application/octet-stream";
      const previewUrl = mime.startsWith("image/") ? URL.createObjectURL(file) : null;
      const tooBig = file.size > MAX_ATTACHMENT_BYTES;
      return {
        localId: `${Date.now()}-${Math.random().toString(36).slice(2, 8)}-${idx}`,
        file,
        name,
        mime,
        bytes: file.size,
        previewUrl,
        status: tooBig ? "error" : "uploading",
        error: tooBig ? "Exceeds 25 MB limit" : undefined,
      };
    });
    setPending((old) => [...old, ...next]);
    for (const item of next) {
      if (item.status === "uploading") void uploadItem(item, roomCode);
    }
  }

  function removePending(localId: string) {
    removedIds.current.add(localId);
    const id = uploadedIds.current.get(localId);
    if (id !== undefined) discardUpload(code, id);
    // SQLite dùng lại id vừa xoá: giữ lại thì lúc rời phòng xoá nhầm file tải lên sau đó.
    uploadedIds.current.delete(localId);
    setPending((old) => {
      const victim = old.find((p) => p.localId === localId);
      if (victim?.previewUrl) URL.revokeObjectURL(victim.previewUrl);
      return old.filter((p) => p.localId !== localId);
    });
  }

  function retryPending(localId: string) {
    const item = pending.find((p) => p.localId === localId);
    if (!item || item.bytes > MAX_ATTACHMENT_BYTES) return;
    setPending((old) => old.map((p) => (p.localId === localId ? { ...p, status: "uploading", error: undefined } : p)));
    void uploadItem({ ...item, status: "uploading", error: undefined }, code);
  }

  function handlePaste(e: ClipboardEvent<HTMLTextAreaElement>) {
    const dt = e.clipboardData;
    if (!dt) return;
    const files: File[] = [];
    if (dt.items) {
      for (const item of Array.from(dt.items)) {
        if (item.kind === "file") {
          const f = item.getAsFile();
          if (f) files.push(f);
        }
      }
    }
    if (!files.length && dt.files?.length) {
      files.push(...Array.from(dt.files));
    }
    // Chép từ Word/Excel có cả chữ lẫn ảnh vẽ lại vùng chữ: chỉ dán chữ.
    const hasText = !!dt.getData("text/plain");
    const attach = hasText ? files.filter((f) => !isClipboardRender(f)) : files;
    if (!attach.length) return;
    if (!hasText) e.preventDefault();
    addFiles(attach, true);
  }

  function hasFilesTransfer(e: DragEvent<HTMLDivElement>): boolean {
    return Array.from(e.dataTransfer?.types ?? []).includes("Files");
  }

  function handleDragEnter(e: DragEvent<HTMLDivElement>) {
    if (!hasFilesTransfer(e)) return;
    e.preventDefault();
    dragDepth.current += 1;
    setDragging(true);
  }

  function handleDragOver(e: DragEvent<HTMLDivElement>) {
    if (!hasFilesTransfer(e)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "copy";
  }

  function handleDragLeave(e: DragEvent<HTMLDivElement>) {
    if (!hasFilesTransfer(e)) return;
    dragDepth.current = Math.max(0, dragDepth.current - 1);
    if (dragDepth.current === 0) setDragging(false);
  }

  function handleDrop(e: DragEvent<HTMLDivElement>) {
    if (!hasFilesTransfer(e)) return;
    e.preventDefault();
    dragDepth.current = 0;
    setDragging(false);
    const dropped = Array.from(e.dataTransfer.files ?? []);
    if (dropped.length) addFiles(dropped);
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

  const items: Item[] = [
    ...messages.filter((m) => m.kind !== "handoff").map((m) => ({ kind: "msg" as const, at: m.created_at, key: `m${m.id}`, m })),
    // Yêu cầu đã quyết định thành dòng sự kiện (bỏ expired); yêu cầu đang chờ hiện thành thẻ ở cuối.
    ...perms.filter((p) => p.status in PERM_VERB).map((p) => ({ kind: "perm" as const, at: p.decided_at ?? p.created_at, key: `p${p.id}`, p })),
  ].sort((a, b) => a.at - b.at || a.key.localeCompare(b.key));
  const pendingPerms = perms.filter((p) => p.status === "pending");
  const master = props.members.find((m) => m.master);
  // Agent Strix mở đang chạy một lượt; câu trả lời của lượt sẽ tự hiện trong chat. Hub gửi
  // `activity` suốt lượt, kể cả khi agent tự báo done/waiting giữa chừng.
  const working = props.members.filter((m) => m.launched && (m.activity || m.status === "working"));

  useEffect(() => {
    if (stick.current) bottom.current?.scrollIntoView({ block: "end" });
  }, [items.length, pendingPerms.length, working.length]);

  // Nội dung cao lên mà số mục không đổi (thẻ tiến độ thêm bước, mở danh sách, ảnh tải xong):
  // đang ở cuối thì giữ ở cuối, đang đọc phía trên thì không đụng vào.
  useEffect(() => {
    if (!timeline.current) return;
    const observer = new ResizeObserver(() => {
      const el = scroller.current;
      if (el && stick.current) el.scrollTop = el.scrollHeight;
    });
    observer.observe(timeline.current);
    return () => observer.disconnect();
  }, []);

  const readyFiles = pending.filter((p) => p.status === "ready" && p.attachment);
  const hasUploading = pending.some((p) => p.status === "uploading");

  async function send() {
    const t = text.trim();
    if ((!t && readyFiles.length === 0) || sending || hasUploading) return;
    setSending(true);
    setError(null);
    const room = code;
    const sentIds = readyFiles.map((p) => p.attachment!.id);
    const sentLocalIds = new Set(readyFiles.map((p) => p.localId));
    // Đang gửi thì không còn là "chưa gửi": rời phòng lúc này không được xoá chúng.
    sentLocalIds.forEach((id) => uploadedIds.current.delete(id));
    try {
      await hub.say(room, t, sentIds);
      // Chỉ xóa nháp nếu người dùng chưa gõ thêm trong lúc đang gửi.
      if (draftFor.current !== room ? loadDraft(room).trim() === t : latest.current.trim() === t) {
        saveDraft(room, "");
        if (draftFor.current === room) setText("");
      }
      if (draftFor.current === room && sentLocalIds.size > 0) {
        setPending((old) => {
          old.forEach((p) => { if (sentLocalIds.has(p.localId) && p.previewUrl) URL.revokeObjectURL(p.previewUrl); });
          return old.filter((p) => !sentLocalIds.has(p.localId));
        });
      }
      stick.current = true;
      props.onChanged();
    } catch (e) {
      // Gửi hỏng: chip còn đó thì lại là chưa gửi, đã rời phòng thì xoá.
      readyFiles.forEach((p) => {
        if (mounted.current && draftFor.current === room) uploadedIds.current.set(p.localId, p.attachment!.id);
        else discardUpload(room, p.attachment!.id);
      });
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

  const proposed = props.handoffs.filter((h) => h.status === "proposed");

  return (
    <div className="chat-shell"
      onDragEnter={handleDragEnter}
      onDragOver={handleDragOver}
      onDragLeave={handleDragLeave}
      onDrop={handleDrop}>
      {dragging && (
        <div className="drop-overlay" aria-hidden="true">
          <div className="drop-box">
            {Icon.paperclip(24)}
            <span>Drop files or images here to attach</span>
          </div>
        </div>
      )}
      <div className="scroll" ref={scroller}
        onScroll={(e) => { const el = e.currentTarget; stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80; }}>
        <div className="timeline" ref={timeline}>
          {items.length === 0 && (
            <div className="empty" style={{ height: 240 }}>
              <p>No messages yet.</p>
              <p className="small">
                {master
                  ? "Describe what you need. Master answers and brings in other agents."
                  : "Add a Master agent first with the button at the top right, then describe what you need."}
              </p>
            </div>
          )}
          {items.map((it) => {
            if (it.kind === "perm") {
              return <div key={it.key} className="event">{PERM_VERB[it.p.status]}: <span className="mono">{rulesText(it.p)}</span></div>;
            }
            const m = it.m;
            if (m.kind === "event") return <div key={it.key} className="event">{m.body}</div>;
            const atts = attachmentsOf(m, props.files);
            if (isMine(m)) {
              return (
                <div key={it.key} className="me">
                  <div className="bubble">
                    {m.body.trim() && <div className="msg-body">{m.body}</div>}
                    <MessageAttachments items={atts} onOpen={props.onOpenFile} />
                  </div>
                  <div className="meta">{timeOf(m.created_at)}</div>
                </div>
              );
            }
            return (
              <AgentMessage key={it.key} body={m.body} onOpenFile={props.onOpenPath} meta={<>
                <b style={{ color: roleColor(m.role) }}>{m.role ?? m.from}</b>
                {m.role && <span>{m.from}</span>}
                <span>{timeOf(m.created_at)}</span>
              </>}>
                <MessageAttachments items={atts} onOpen={props.onOpenFile} />
              </AgentMessage>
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
          {working.map((m) => <AgentActivity key={`w${m.id}`} member={m} />)}
          <div ref={bottom} />
        </div>
      </div>
      <div className="composer">
        {error && <p className="err small" style={{ margin: "0 0 6px" }}>{error}</p>}
        {pending.length > 0 && (
          <div className="attach-strip" aria-label="Pending attachments">
            {pending.map((p) => (
              <div key={p.localId} className={`attach-chip ${p.previewUrl ? "has-img" : ""} ${p.status === "error" ? "is-err" : ""}`}>
                {p.previewUrl ? (
                  <img className="attach-thumb" src={p.previewUrl} alt={p.name} />
                ) : (
                  <span className="attach-ic">{Icon.file(16)}</span>
                )}
                <div className="attach-info">
                  <span className="attach-name" title={p.name}>{p.name}</span>
                  <span className="attach-sub">
                    {p.status === "uploading" && "Uploading…"}
                    {p.status === "ready" && formatBytes(p.bytes)}
                    {p.status === "error" && <span className="err" title={p.error}>{p.error ?? "Upload failed"}</span>}
                  </span>
                </div>
                {p.status === "error" && p.bytes <= MAX_ATTACHMENT_BYTES && (
                  <button type="button" className="attach-act" aria-label={`Retry ${p.name}`} title="Retry"
                    onClick={() => retryPending(p.localId)}>{Icon.refresh(14)}</button>
                )}
                <button type="button" className="attach-act" aria-label={`Remove ${p.name}`} title="Remove"
                  disabled={sending && p.status === "ready"}
                  onClick={() => removePending(p.localId)}>{Icon.x(14)}</button>
              </div>
            ))}
          </div>
        )}
        <form onSubmit={(e) => { e.preventDefault(); void send(); }}>
          <input ref={fileInput} type="file" multiple className="sr" tabIndex={-1}
            onChange={(e) => {
              const list = Array.from(e.target.files ?? []);
              if (list.length) addFiles(list);
              e.target.value = "";
            }} />
          <button type="button" className="btn icon-btn" aria-label="Attach files"
            title={props.hasFolder === false ? "Room has no project folder" : "Attach files (or paste/drop)"}
            onClick={() => fileInput.current?.click()}>
            {Icon.paperclip(18)}
          </button>
          <label htmlFor="msg" className="sr">Message</label>
          <textarea id="msg" className="field" rows={1} value={text}
            placeholder={master
              ? (props.compact ? "Message Master, or @role (paste image or drop files)" : "Message Master, or @role to reach another agent (paste image or drop files)")
              : (props.compact ? "Message, or @role" : "Message the room, or @role to wake one agent (paste image or drop files)")}
            onChange={(e) => edit(e.target.value)}
            onPaste={handlePaste}
            onKeyDown={(e) => { if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); void send(); } }} />
          <button className="pri icon-btn" style={{ padding: 0, display: "inline-flex", alignItems: "center", justifyContent: "center" }}
            aria-label="Send" disabled={sending || hasUploading || (!text.trim() && readyFiles.length === 0)}>{Icon.send()}</button>
        </form>
      </div>
    </div>
  );
}
