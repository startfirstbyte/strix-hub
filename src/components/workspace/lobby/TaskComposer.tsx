import { useRef } from "react";
import { Icon } from "../../../lib/icons";
import AttachmentStrip from "../chat/AttachmentStrip";
import { filesFromPaste, type PendingFile } from "../chat/useAttachments";

/** The task box of the New room screen, with its files and the Open room button. */
export default function TaskComposer({ task, files, busy, canOpen, onTask, onAddFiles, onRemoveFile, onOpen }: {
  task: string;
  files: PendingFile[];
  /** A room is being opened. */
  busy: boolean;
  /** A team is ready and someone in it is signed in. */
  canOpen: boolean;
  onTask: (task: string) => void;
  onAddFiles: (files: File[], fromPaste?: boolean) => void;
  onRemoveFile: (localId: string) => void;
  onOpen: () => void;
}) {
  const fileInput = useRef<HTMLInputElement>(null);

  return (
    <div className="composer-box setup-box is-raised">
      <textarea
        aria-label="Task"
        autoFocus
        placeholder="Describe the task, e.g. add Apple Pay with regression tests"
        value={task}
        disabled={busy}
        onChange={(e) => onTask(e.target.value)}
        onPaste={(e) => onAddFiles(filesFromPaste(e), true)}
        onKeyDown={(e) => {
          if (e.key !== "Enter" || e.shiftKey || e.nativeEvent.isComposing) return;
          e.preventDefault();
          // Enter opens a room only for a task; the button still opens an empty one.
          if (!task.trim() && files.length === 0) return;
          onOpen();
        }}
      />
      <AttachmentStrip pending={files} sending={busy} onRetry={onOpen} onRemove={onRemoveFile} />
      <div className="setup-row">
        {/* No menu as in chat: linking project files needs a room, which does not exist yet. */}
        <input
          ref={fileInput}
          type="file"
          multiple
          className="sr"
          tabIndex={-1}
          onChange={(e) => {
            onAddFiles(Array.from(e.target.files ?? []));
            e.target.value = "";
          }}
        />
        <button
          type="button"
          className="composer-attach"
          aria-label="Attach files"
          title="Attach files (or paste/drop)"
          disabled={busy}
          onClick={() => fileInput.current?.click()}
        >
          {Icon.plus(16)}
        </button>
        <span className="setup-actions">
          <button
            type="button"
            className="pri"
            title="Open room (Enter). Shift+Enter adds a line."
            disabled={busy || !canOpen}
            onClick={onOpen}
          >
            {busy ? "Opening…" : "Open room"}
            {Icon.arrowUp(16)}
          </button>
        </span>
      </div>
    </div>
  );
}
