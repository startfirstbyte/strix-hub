import type { CSSProperties, ReactNode, RefObject } from "react";
import type { RoomDetail } from "../../../lib/api";

/** How the chat shares the row with the panels beside it. */
function paneStyle(hidden: boolean, widePanel: boolean, width: number, compact: boolean): CSSProperties | undefined {
  if (hidden) return { display: "none" };
  if (widePanel) return { flexBasis: width };
  if (compact) return { flex: "1 1 0" };
  return undefined;
}

/** The section that holds the chat, under a notice while Strix is low on memory. */
export default function ChatPane({ paneRef, compact, hidden, widePanel, width, memoryPause, children }: {
  paneRef: RefObject<HTMLElement | null>;
  compact: boolean;
  /** An expanded Canvas takes the whole row. */
  hidden: boolean;
  /** Canvas or the preview is beside the chat, which then keeps the width the user gave it. */
  widePanel: boolean;
  width: number;
  memoryPause: RoomDetail["memory_pause"];
  children: ReactNode;
}) {
  return (
    <section ref={paneRef} className={compact ? "room split" : "room"} aria-label="Room"
      style={paneStyle(hidden, widePanel, width, compact)}>
      {memoryPause && (
        <div className="strip small" role="status" style={{ margin: "0 32px 8px" }}>
          Low memory ({memoryPause.free_percent}% free): Strix is not starting new turns. Running turns continue and messages are kept; agents wake again at {memoryPause.resume_percent}% free.
        </div>
      )}
      {children}
    </section>
  );
}
