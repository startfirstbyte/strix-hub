import { useId } from "react";
import { hub, type McpPolicy, type McpTool, type McpValidServer } from "../../../lib/api";
import McpActionError from "./McpActionError";
import { listedTools, toolRule } from "./mcpServerModel";
import { useMcpAction } from "./useMcpAction";

const POLICIES: Record<McpPolicy, string> = { allow: "Allow", ask: "Ask", block: "Block" };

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
    <li className="mcp-tool">
      <b className="mono mcp-text">{tool.name}</b>
      {tool.description && <span className="small muted mcp-description">{tool.description}</span>}
      <div className="row mcp-wrap">
        <div className="row" role="group" aria-label={`Policy for ${label}`}>
          {(Object.keys(POLICIES) as McpPolicy[]).map((policy) => (
            <button key={policy} type="button" className="btn-sm mcp-policy" aria-pressed={rule.policy === policy}
              aria-label={`${POLICIES[policy]} ${label}`} disabled={disabled}
              onClick={() => {
                if (policy !== rule.policy || rule.changed) save(policy, rule.readOnly);
              }}>
              {POLICIES[policy]}
            </button>
          ))}
        </div>
        <label className="row small">
          <input type="checkbox" checked={rule.readOnly} disabled={disabled} aria-label={`Read-only: ${label}`}
            aria-describedby={suggested ? `${id}-hint` : undefined}
            onChange={(event) => save(rule.policy, event.target.checked)} />
          Read-only
        </label>
        {rule.changed && <span className="chip">Definition changed</span>}
      </div>
      {suggested && (
        <span className="small muted" id={`${id}-hint`}>
          The server says this tool only reads. Mark it read-only if you agree.
        </span>
      )}
      <McpActionError error={change.error} onDismiss={change.dismiss} />
    </li>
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
    <ul className="mcp-list" aria-label={`Tools of ${server.name}`}>
      {tools.map((tool) => (
        <McpToolItem key={tool.name} server={server} tool={tool} refresh={refresh} />
      ))}
    </ul>
  );
}
