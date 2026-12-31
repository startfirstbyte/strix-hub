import { useMemo, useState, type ReactNode } from "react";
import type { FileRef } from "../../lib/reply";
import { CanvasText } from "./markdown/CanvasLink";
import { OpenFileContext } from "./markdown/inline";
import { RawToggle } from "./markdown/MessageActions";
import { blocks } from "./MessageMarkdown";
import { hasTable, messageTokens } from "./messageView";

export default function UserMessage({ body, timestamp, status, onOpenFile, images, children }: {
  body: string;
  timestamp?: string;
  status?: ReactNode;
  onOpenFile: (file: FileRef) => void;
  /** Pictures, shown above the bubble. */
  images?: ReactNode;
  /** Other content of the bubble. Pass nothing when there is none, or the bubble shows empty. */
  children?: ReactNode;
}) {
  const { tokens, wide } = useMemo(() => {
    const tokens = messageTokens(body);
    return { tokens, wide: hasTable(tokens) };
  }, [body]);
  const [raw, setRaw] = useState(false);
  const hasBubble = wide || body.trim() || children;
  return (
    <div className={wide ? "me with-table" : "me"}>
      {images}
      {hasBubble && (
        <div className="bubble">
          {wide ? (
            <OpenFileContext.Provider value={onOpenFile}>
              {raw ? <pre className="mono reply-raw">{body}</pre> : <div className="md-reply">{blocks(tokens)}</div>}
            </OpenFileContext.Provider>
          ) : body.trim() && <div className="msg-body"><CanvasText text={body} /></div>}
          {children}
        </div>
      )}
      {(wide || timestamp) && (
        <div className="meta">
          {wide && <RawToggle raw={raw} onToggle={() => setRaw((value) => !value)} />}
          {timestamp}
        </div>
      )}
      {status}
    </div>
  );
}
