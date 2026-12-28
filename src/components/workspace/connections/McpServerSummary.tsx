import type { McpServer } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import { serverName, serverStateText, serverTone, toolCountText, toolTotals, withToolRules } from "./mcpServerModel";

function McpToolTotals({ server }: { server: McpServer }) {
  const shown = withToolRules(server);
  if (!shown) return null;
  const totals = toolTotals(shown);
  if (!totals) return <span className="small muted mcp-totals">No tool list yet</span>;
  return (
    <>
      <span className="small muted mcp-totals">
        {toolCountText(totals.total)} · {totals.readOnly} read-only
      </span>
      {totals.changed > 0 && <span className="chip">{toolCountText(totals.changed)} changed</span>}
    </>
  );
}

/** The name, state and tool counts of a server. The name opens the details, which an invalid server lacks. */
export default function McpServerSummary({ server, nameId, detailsId, open, onToggle }: {
  server: McpServer;
  nameId: string;
  detailsId: string;
  open: boolean;
  onToggle: () => void;
}) {
  const name = serverName(server);
  return (
    <>
      <h3 id={nameId} className="mcp-title mcp-text">
        {server.trust === "invalid" ? name : (
          <button type="button" className="mcp-toggle" aria-expanded={open} aria-controls={detailsId}
            onClick={onToggle}>
            {Icon.chevronRight(14)}
            <span className="mcp-text">{name}</span>
          </button>
        )}
      </h3>
      <span className="row small muted">
        <span className={`status-dot is-${serverTone(server)}`} aria-hidden="true" />
        {serverStateText(server)}
      </span>
      <McpToolTotals server={server} />
    </>
  );
}
