import { useMemo, useReducer, type ReactNode } from "react";
import type { FileRef } from "../../lib/reply";
import { blocks, OpenFileContext, RawToggle } from "./MessageMarkdown";
import { hasTable, messageTokens, messageView } from "./messageView";

export default function UserMessage({ body, timestamp, onOpenFile, children }: {
  body: string;
  timestamp: string;
  onOpenFile: (file: FileRef) => void;
  children: ReactNode;
}) {
  const { tokens, wide } = useMemo(() => {
    const tokens = messageTokens(body);
    return { tokens, wide: hasTable(tokens) };
  }, [body]);
  const [view, dispatch] = useReducer(messageView, "formatted");
  const raw = wide && view === "raw";
  return (
    <div className={wide ? "me with-table" : "me"}>
      <div className="bubble">
        <OpenFileContext.Provider value={onOpenFile}>
          {raw ? <pre className="mono reply-raw">{body}</pre> :
            tokens.length > 0 && <div className="md-reply">{blocks(tokens)}</div>}
        </OpenFileContext.Provider>
        {children}
      </div>
      <div className="meta">
        {wide && <RawToggle raw={raw} onToggle={() => dispatch("toggleRaw")} />}
        {timestamp}
      </div>
    </div>
  );
}
