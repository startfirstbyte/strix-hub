import { useId, useState } from "react";
import { hub, type McpPolicy, type McpTool, type McpValidServer } from "../../../lib/api";
import McpActionError from "./McpActionError";
import { listedTools, toolRule } from "./mcpServerModel";
import { useMcpAction } from "./useMcpAction";

const POLICIES: Record<McpPolicy, string> = { allow: "Allow", ask: "Ask", block: "Block" };
const READ_ONLY_HINT = "Review and other read-only turns can use only ticked tools";

/** The tool's name, which opens its description where it has one. */
function McpToolName({ tool }: { tool: McpTool }) {
  const id = useId();
  const [open, setOpen] = useState(false);
  if (!tool.description) return <b className="mono mcp-text">{tool.name}</b>;
  return (
    <>
      <button type="button" className="mcp-name mono mcp-text" aria-expanded={open} aria-controls={id}
        onClick={() => setOpen((shown) => !shown)}>
        {tool.name}
      </button>
      <span id={id} className={`small muted mcp-description${open ? " is-open" : ""}`}>{tool.description}</span>
    </>
  );
}

function McpToolItem({ server, tool, refresh }: {
  server: McpValidServer;
  tool: McpTool;
  refresh: () => Promise<unknown>;
}) {
  const id = useId();
  const change = useMcpAction();
  const rule = toolRule(server, tool.name);
  const label = `${tool.name} on ${server.name}`;
  const disabled = change.pending || server.trust !== "trusted";
  const suggested = tool.annotations?.readOnlyHint === true && !rule.readOnly;

  function save(policy: McpPolicy, readOnly: boolean) {
    void change.run("Could not save the tool rule", async () => {
      try {
        await hub.setMcpToolPolicy(server.id, {
          revision: server.revision,
          tool: tool.name,
          fingerprint: server.tool_fingerprints[tool.name],
          policy,
          read_only: readOnly,
        });
      } finally {
        // A refused choice means the list on screen is old.
        await refresh();
      }
    });
  }

  return (
    <tr className="mcp-tool">
      <td>
        <McpToolName tool={tool} />
        {rule.changed && <span className="chip">Definition changed</span>}
        {suggested && (
          <span className="small muted mcp-text mcp-suggestion" id={`${id}-hint`}>
            The server says this tool only reads. Mark it read-only if you agree.
          </span>
        )}
        <McpActionError error={change.error} onDismiss={change.dismiss} />
      </td>
      <td>
        <div className="seg mcp-seg" role="group" aria-label={`Policy for ${label}`}>
          {(Object.keys(POLICIES) as McpPolicy[]).map((policy) => (
            <button key={policy} type="button" aria-pressed={rule.policy === policy}
              aria-label={`${POLICIES[policy]} ${label}`} disabled={disabled}
              onClick={() => {
                if (policy !== rule.policy || rule.changed) save(policy, rule.readOnly);
              }}>
              {POLICIES[policy]}
            </button>
          ))}
        </div>
      </td>
      <td className="mcp-read-only">
        <input type="checkbox" checked={rule.readOnly} disabled={disabled} aria-label={`Read-only: ${label}`}
          aria-describedby={suggested ? `${id}-hint` : undefined}
          onChange={(event) => save(rule.policy, event.target.checked)} />
      </td>
    </tr>
  );
}

export default function McpToolList({ server, refresh }: {
  server: McpValidServer;
  refresh: () => Promise<unknown>;
}) {
  const tools = listedTools(server);
  if (tools === null) return <p className="small muted">No tool list yet. Test the server to list its tools.</p>;
  if (tools.length === 0) return <p className="small muted">The server listed no tools.</p>;
  return (
    <div className="mcp-tools-frame">
      <table className="mcp-tools" aria-label={`Tools of ${server.name}`}>
        <thead>
          <tr>
            <th scope="col">Tool</th>
            <th scope="col" className="mcp-approval-column">Approval</th>
            <th scope="col" className="mcp-read-only-column" title={READ_ONLY_HINT}>
              Read-only turns
              <span className="visually-hidden">. {READ_ONLY_HINT}</span>
            </th>
          </tr>
        </thead>
        <tbody>
          {tools.map((tool) => (
            <McpToolItem key={tool.name} server={server} tool={tool} refresh={refresh} />
          ))}
        </tbody>
      </table>
    </div>
  );
}
