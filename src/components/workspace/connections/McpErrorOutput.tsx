import { useId, useState } from "react";
import { hub } from "../../../lib/api";
import { useHubQuery } from "../../../stores/hubQueries";
import { errorOutputKey } from "./mcpServerModel";

/** As often as the server list, so the output follows the failure shown beside it. */
const POLL_MS = 10_000;

function Output({ serverId, folder, label }: { serverId: number; folder: string; label: string }) {
  const outputs = useHubQuery(errorOutputKey(serverId), () => hub.mcpServerErrorOutput(serverId), POLL_MS);
  if (outputs.error) {
    return <span className="small err mcp-text" role="alert">Could not load the error output: {outputs.error}</span>;
  }
  if (!outputs.data) return <span className="small muted" role="status">Loading error output…</span>;
  const failed = outputs.data.find((entry) => entry.folder === folder);
  if (!failed) return <span className="small muted">This process is no longer failed, so its output is gone.</span>;
  if (!failed.output) return <span className="small muted">The server wrote no error output.</span>;
  return (
    <>
      <span className="xs muted">Written by the server, last 16 KB. Check it for private data before you share it.</span>
      <pre className="mono mcp-error-output" tabIndex={0} role="region" aria-label={label}>{failed.output}</pre>
    </>
  );
}

/** The stderr of a failed process. It is read only while open, because it can hold private data. */
export default function McpErrorOutput({ serverId, name, folder }: {
  serverId: number;
  name: string;
  folder: string;
}) {
  const id = useId();
  const [open, setOpen] = useState(false);
  const label = `Error output of ${name} in ${folder}`;
  return (
    <>
      <button type="button" className="btn-sm mcp-error-toggle" aria-expanded={open} aria-controls={id}
        aria-label={label} onClick={() => setOpen((shown) => !shown)}>
        Error output
      </button>
      <div className="mcp-error-box" id={id} hidden={!open}>
        {open && <Output serverId={serverId} folder={folder} label={label} />}
      </div>
    </>
  );
}
