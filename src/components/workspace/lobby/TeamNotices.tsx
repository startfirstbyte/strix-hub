import Notice from "./Notice";

/** Why there is no agent to open a room with: none is signed in, or the setup could not be read. */
export default function TeamNotices({ noneConnected, loadError, onOpenConnections, onReload }: {
  noneConnected: boolean;
  /** The failed read, if one failed. */
  loadError: Error | null | undefined;
  onOpenConnections: () => void;
  onReload: () => void;
}) {
  return (
    <>
      {noneConnected && (
        <Notice
          title="No agent is signed in"
          err={false}
          actions={
            <button type="button" className="btn-sm" onClick={onOpenConnections}>
              Open Connections
            </button>
          }
        >
          Sign in to Claude, Codex or Antigravity to open a room. Your task stays here.
        </Notice>
      )}
      {loadError && (
        <Notice
          title="Strix could not load your agents"
          actions={
            <>
              <button type="button" className="btn-sm" onClick={onReload}>
                Try again
              </button>
              <details className="setup-details">
                <summary>Technical details</summary>
                <p className="small">{String(loadError)}</p>
              </details>
            </>
          }
        >
          Your task is safe.
        </Notice>
      )}
    </>
  );
}
