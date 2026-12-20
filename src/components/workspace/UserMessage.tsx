import { useMemo, useState, type ReactNode } from "react";
import type { FileRef } from "../../lib/reply";
import { CanvasText } from "./markdown/CanvasLink";
import { OpenFileContext } from "./markdown/inline";
import { RawToggle } from "./markdown/MessageActions";
import { blocks } from "./MessageMarkdown";
import { hasTable, messageTokens } from "./messageView";

export default function UserMessage({ body, timestamp, status, onOpenFile, children }: {
  body: string;
  timestamp?: string;
  status?: ReactNode;
  onOpenFile: (file: FileRef) => void;
  children: ReactNode;
}) {
  const { tokens, wide } = useMemo(() => {
    const tokens = messageTokens(body);
    return { tokens, wide: hasTable(tokens) };
  }, [body]);
  const [raw, setRaw] = useState(false);
  return (
    <div className={wide ? "me with-table" : "me"}>
      <div className="bubble">
        {wide ? (
          <OpenFileContext.Provider value={onOpenFile}>
            {raw ? <pre className="mono reply-raw">{body}</pre> : <div className="md-reply">{blocks(tokens)}</div>}
          </OpenFileContext.Provider>
        ) : body.trim() && <div className="msg-body"><CanvasText text={body} /></div>}
        {children}
      </div>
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
