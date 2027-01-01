import { Icon } from "../../../lib/icons";
import type { LobbyFailure } from "./newRoomDraft";
import Notice from "./Notice";

/** Ties a control to the message below that names what it is missing. */
export function fieldError(failure: LobbyFailure | null, kind: "folder" | "agents") {
  const invalid = failure?.kind === kind;
  return { invalid, describedBy: invalid ? `${kind}-error` : undefined };
}

/** Why the room did not open, with what the user can do about it. */
export default function LobbyFailureMessage({ failure, granted, onRetry, onOpenInAuto, onLeaveOut, onDismiss }: {
  failure: LobbyFailure;
  /** Full access is still confirmed, so opening again asks for it again. */
  granted: boolean;
  onRetry: () => void;
  onOpenInAuto: () => void;
  onLeaveOut: (localIds: string[]) => void;
  onDismiss: () => void;
}) {
  const retryButton = (
    <button type="button" className="btn-sm" onClick={onRetry}>
      Try again
    </button>
  );

  switch (failure.kind) {
    case "folder":
      return (
        <p className="field-error" id="folder-error" role="alert">
          {Icon.warning(14)}Choose a project folder first. The agents read and edit files there.
        </p>
      );
    case "agents":
      return (
        <p className="field-error" id="agents-error" role="alert">
          {Icon.warning(14)}Choose at least one agent.
        </p>
      );
    case "uploads": {
      const one = failure.failed.length === 1;
      return (
        <Notice
          title={one ? `"${failure.failed[0].name}" could not be uploaded` : `${failure.failed.length} files could not be uploaded`}
          actions={
            <>
              {retryButton}
              <button type="button" className="btn-sm" onClick={() => onLeaveOut(failure.failed.map((file) => file.localId))}>
                {one ? "Open without it" : "Open without them"}
              </button>
            </>
          }
        >
          Nothing was sent. Your task and files are still here, so you can try again.
        </Notice>
      );
    }
    case "grant":
      return (
        <Notice
          title="Full access could not be turned on"
          actions={
            <>
              {/* The confirmation is not kept after leaving the screen, so only Auto is left then. */}
              {granted && retryButton}
              <button type="button" className="btn-sm" onClick={onOpenInAuto}>
                Open in Auto
              </button>
            </>
          }
        >
          Nothing was sent. {failure.detail}
        </Notice>
      );
    case "other":
      return <Notice title={failure.title} actions={retryButton}>{failure.detail}</Notice>;
    case "notice":
      return (
        <Notice
          title={failure.title}
          actions={
            <button type="button" className="btn-sm" onClick={onDismiss}>
              Dismiss
            </button>
          }
        >
          {failure.detail}
        </Notice>
      );
    default: {
      const unknown: never = failure;
      return unknown;
    }
  }
}
