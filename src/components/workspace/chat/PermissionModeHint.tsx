import type { RoomPermissionMode } from "../../../lib/api";
import { formatModeLabel } from "../PermissionModeMenu";

/** A write turn that still runs in an earlier permission mode than the room's. */
export interface OutdatedTurn {
  label: string;
  /** `null`: the turn began before the room had a stored mode. */
  mode: RoomPermissionMode | null;
  applying: boolean;
  error: string | null;
  onApply: () => void;
}

/** The line under the message box: what a mode change does to the turns that run now. */
export default function PermissionModeHint({ error, working, fullAccessTurn, outdatedTurn }: {
  error: string | null;
  working: boolean;
  /** Ending Full access reaches this turn at once, so "the next turn" would be wrong. */
  fullAccessTurn?: boolean;
  outdatedTurn?: OutdatedTurn;
}) {
  // The hook reports a failure to apply only when it is newer than the last mode change.
  const failure = outdatedTurn?.error ?? error;
  return (
    <>
      {failure && <div className="composer-hint err" role="alert">{failure}</div>}
      {outdatedTurn && (
        <div className="composer-hint apply-mode">
          <span>
            {outdatedTurn.label} is still running in {outdatedTurn.mode ? formatModeLabel(outdatedTurn.mode) : "the earlier settings"}.
          </span>
          <button type="button" className="btn small" disabled={outdatedTurn.applying}
            aria-describedby="apply-mode-note" title="Stops the current step and continues in the same session."
            onClick={outdatedTurn.onApply}>
            {outdatedTurn.applying ? "Applying…" : "Apply now"}
          </button>
          <span id="apply-mode-note" className="sr">Stops the current step and continues in the same session.</span>
        </div>
      )}
      {!failure && !outdatedTurn && working && !fullAccessTurn && (
        <div className="composer-hint">Permission mode changes apply to the next turn.</div>
      )}
    </>
  );
}
