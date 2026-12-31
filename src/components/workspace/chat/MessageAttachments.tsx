import { useEffect, useState } from "react";
import { usePreviewPressed } from "../preview/previewItem";
import { hub, type Attachment, type Message } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import { useCanvasLink } from "../markdown/CanvasLink";
import { thumbnailUrl } from "./thumbnail";
import { formatBytes } from "./useAttachments";

const IMAGE_CACHE = new Map<string, string>();
// Limited by capacity rather than number of pictures: most entries are small copies, but a GIF is kept
// as it is and can be up to 25 MB.
const IMAGE_CACHE_CHARS = 16 * 1024 * 1024;
let imageCacheSize = 0;

/**
 * The Hub can reuse a deleted attachment's ID, so the ID alone does not identify an image. Attachments with
 * equal hashes can point to different files on disk, so they do not share an entry either.
 */
function imageKey(file: Attachment): string {
  if (file.sha256) return `${file.id}:${file.sha256}:${file.mime}`;
  return `${file.id}:${file.created_at}:${file.bytes}:${file.path}`;
}

function cacheImage(key: string, url: string) {
  if (IMAGE_CACHE.has(key) || url.length > IMAGE_CACHE_CHARS) return;
  for (const [oldKey, old] of IMAGE_CACHE) {
    if (imageCacheSize + url.length <= IMAGE_CACHE_CHARS) break;
    IMAGE_CACHE.delete(oldKey);
    imageCacheSize -= old.length;
  }
  IMAGE_CACHE.set(key, url);
  imageCacheSize += url.length;
}

/** Inline thumbnail in the chat bubble. Cache data URLs to avoid flicker during polling. Mount with `key={imageKey(file)}`. */
function AttachmentImage({ file }: { file: Attachment }) {
  const key = imageKey(file);
  const [src, setSrc] = useState<string | null>(() => IMAGE_CACHE.get(key) ?? null);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    const cached = IMAGE_CACHE.get(key);
    if (cached) {
      // eslint-disable-next-line react-hooks/set-state-in-effect -- shows a thumbnail cached since the first render.
      setSrc(cached);
      return;
    }
    let alive = true;
    hub.file(file.id)
      .then(async (res) => {
        // A row that scrolled away while the file was read is not worth decoding.
        if (!alive) return;
        if (!res.data_url) {
          setFailed(true);
          return;
        }
        const url = await thumbnailUrl(res.data_url, file.mime);
        // An agent can overwrite an attached file, so cache only bytes that still match its hash.
        if (!file.sha256 || res.sha256 === file.sha256) cacheImage(key, url);
        if (alive) setSrc(url);
      })
      .catch(() => {
        if (alive) setFailed(true);
      });
    return () => { alive = false; };
  }, [file.id, file.sha256, file.mime, key]);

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

/** Merge message attachments and room files, deduplicating by ID. */
export function attachmentsOf(m: Message, roomFiles: Attachment[]): Attachment[] {
  const map = new Map<number, Attachment>();
  for (const f of m.attachments ?? []) map.set(f.id, f);
  for (const f of roomFiles) {
    if (f.message_id === m.id && !map.has(f.id)) map.set(f.id, f);
  }
  return [...map.values()].sort((a, b) => a.id - b.id);
}

/** An attached file that is not shown as an image. An artboard opens in Canvas instead of the file viewer. */
function AttachmentCard({ file, onOpen }: { file: Attachment; onOpen: (f: Attachment) => void }) {
  const pressed = usePreviewPressed();
  const openCanvas = useCanvasLink(file.path);
  return (
    <button type="button" aria-pressed={openCanvas ? undefined : pressed({ kind: "file", file })} className={file.linked ? "card-file linked-file" : "card-file"}
      title={openCanvas ? "Open in Canvas" : undefined}
      onClick={openCanvas ?? ((event) => {
        // WebKit may skip focus on click, and closing the preview returns focus here.
        event.currentTarget.focus();
        onOpen(file);
      })}>
      <span style={{ color: "var(--ink-2)" }}>{openCanvas ? Icon.canvas(18) : Icon.file(18)}</span>
      <span className="grow">
        <span style={{ display: "block", fontWeight: 500 }}>{file.name}</span>
        <span className="small muted">{file.linked ? "Project file · linked" : formatBytes(file.bytes)} · {file.path}</span>
      </span>
    </button>
  );
}

export default function MessageAttachments({ items, onOpen }: { items: Attachment[]; onOpen: (f: Attachment) => void }) {
  const pressed = usePreviewPressed();
  if (!items.length) return null;
  const images = items.filter((f) => !f.linked && f.mime.startsWith("image/"));
  const others = items.filter((f) => f.linked || !f.mime.startsWith("image/"));

  return (
    <div className="msg-attachments">
      {images.length === 1 && (
        <button type="button" aria-pressed={pressed({ kind: "file", file: images[0] })} className="msg-img-btn single" title={`${images[0].name} (${formatBytes(images[0].bytes)})`}
          onClick={(event) => {
            event.currentTarget.focus();
            onOpen(images[0]);
          }}>
          <AttachmentImage key={imageKey(images[0])} file={images[0]} />
          <span className="msg-img-cap">{images[0].name}</span>
        </button>
      )}
      {images.length > 1 && (
        <div className="msg-img-grid">
          {images.map((img) => (
            <button key={img.id} type="button" aria-pressed={pressed({ kind: "file", file: img })} className="msg-img-btn" title={`${img.name} (${formatBytes(img.bytes)})`}
              onClick={(event) => {
                event.currentTarget.focus();
                onOpen(img);
              }}>
              <AttachmentImage key={imageKey(img)} file={img} />
            </button>
          ))}
        </div>
      )}
      {others.map((f) => <AttachmentCard key={f.id} file={f} onOpen={onOpen} />)}
    </div>
  );
}
