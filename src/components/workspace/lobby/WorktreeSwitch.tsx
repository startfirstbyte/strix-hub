import type { FolderWorktree } from "../../../lib/api";

/** Gives the new room a Git worktree of its own, so it does not wait for the project folder. */
export default function WorktreeSwitch({ found, on, busy, onChange }: {
  /** `undefined` until the Hub has answered. */
  found: FolderWorktree | undefined;
  on: boolean;
  busy: boolean;
  onChange: (on: boolean) => void;
}) {
  if (!found?.available) return null;
  return (
    <div className="setup-worktree">
      <label>
        <button type="button" role="switch" className="switch" aria-checked={on} aria-label="New worktree"
          disabled={busy} onClick={() => onChange(!on)}><span /></button>
        New worktree
      </label>
      {found.busy_room && !on && <p className="small" role="status">
        An agent is editing this folder in {found.busy_room}. Turn on New worktree to work at the same time.</p>}
      <p className="small muted">Starts from the last commit. Uncommitted changes and ignored files are not copied.</p>
    </div>
  );
}
