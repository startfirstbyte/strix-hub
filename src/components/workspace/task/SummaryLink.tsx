import type { ReactNode } from "react";
import { stopSummaryKey } from "./TaskFile";

/** A button inside a task's summary row: using it must not open or close the task. */
export default function SummaryLink({ onClick, children }: { onClick: () => void; children: ReactNode }) {
  return (
    <button type="button" className="task-link"
      onClick={(event) => {
        event.preventDefault();
        event.stopPropagation();
        onClick();
      }}
      onKeyDown={stopSummaryKey}
      onKeyUp={stopSummaryKey}
    >
      {children}
    </button>
  );
}
