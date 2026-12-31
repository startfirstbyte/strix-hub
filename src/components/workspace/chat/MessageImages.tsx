/** How pictures look in a message. Change this file (and the `.msg-img*` styles) to change their look. */
import { useEffect, useRef, useState, type Ref } from "react";
import { focusTrigger, usePreviewPressed } from "../preview/previewItem";
import { hub, type Attachment } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import { thumbnailUrl } from "./thumbnail";
import { formatBytes } from "./useAttachments";

const IMAGE_CACHE = new Map<string, string>();
// Limited by capacity rather than number of pictures: most entries are small copies, but a GIF is kept
// as it is and can be up to 25 MB.
const IMAGE_CACHE_CHARS = 16 * 1024 * 1024;
let imageCacheSize = 0;
/** Thumbnails a collapsed stack shows, and therefore loads. */
const STACK_DEPTH = 3;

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

/** Inline thumbnail in the chat. Cache data URLs to avoid flicker during polling. Mount with `key={imageKey(file)}`. */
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

/** One square thumbnail that opens its picture. */
function ImageTile({ file, onOpen, ref }: { file: Attachment; onOpen: (f: Attachment) => void; ref?: Ref<HTMLButtonElement> }) {
  const pressed = usePreviewPressed();
  return (
    <button ref={ref} type="button" aria-pressed={pressed({ kind: "file", file })} className="msg-img-btn"
      title={`${file.name} (${formatBytes(file.bytes)})`} aria-label={file.name}
      onClick={(event) => {
        focusTrigger(event);
        onOpen(file);
      }}>
      <AttachmentImage key={imageKey(file)} file={file} />
    </button>
  );
}

/** Several pictures: a pile of cards that fans out into tiles. */
function ImageStack({ images, onOpen }: { images: Attachment[]; onOpen: (f: Attachment) => void }) {
  const pressed = usePreviewPressed();
  // The virtualized chat can remount the row while the preview shows one of these pictures.
  const [expanded, setExpanded] = useState(() => images.some((file) => pressed({ kind: "file", file })));
  // The first tile when expanded, the stack when collapsed.
  const focusTarget = useRef<HTMLButtonElement>(null);
  const toggled = useRef(false);

  useEffect(() => {
    if (!toggled.current) return;
    toggled.current = false;
    focusTarget.current?.focus({ preventScroll: true });
  }, [expanded]);

  const toggle = () => {
    toggled.current = true;
    setExpanded((value) => !value);
  };

  if (!expanded) {
    return (
      <div className="msg-images">
        <button ref={focusTarget} type="button" className="msg-img-stack" aria-expanded="false"
          aria-label={`Show ${images.length} images`} onClick={toggle}>
          {images.slice(0, STACK_DEPTH).map((file) => (
            <span key={file.id} className="msg-img-card">
              <AttachmentImage key={imageKey(file)} file={file} />
            </span>
          ))}
          <span className="msg-img-count">{images.length}</span>
        </button>
      </div>
    );
  }
  return (
    <div className="msg-images is-expanded">
      {images.map((file, i) => <ImageTile key={file.id} ref={i === 0 ? focusTarget : undefined} file={file} onOpen={onOpen} />)}
      <button type="button" className="mini-act" aria-expanded="true" onClick={toggle}>Collapse</button>
    </div>
  );
}

export default function MessageImages({ images, onOpen }: { images: Attachment[]; onOpen: (f: Attachment) => void }) {
  if (!images.length) return null;
  if (images.length > 1) return <ImageStack images={images} onOpen={onOpen} />;
  return (
    <div className="msg-images">
      <ImageTile file={images[0]} onOpen={onOpen} />
    </div>
  );
}
