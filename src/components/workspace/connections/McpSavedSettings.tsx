import type { McpValidServer } from "../../../lib/api";
import McpArguments from "./McpArguments";

/** Everything a confirmation approves, as stored: the settings and the saved tool rules. */
export default function McpSavedSettings({ server }: { server: McpValidServer }) {
  const rules = Object.entries(server.policies);
  return (
    <div className="mcp-review">
      <p className="small">
        These settings were not saved by this copy of Strix, or were changed outside it. Check them before you confirm.
      </p>
      <dl>
        <dt>Command</dt>
        <dd>
          <code className="mcp-part">{server.command}</code>
        </dd>
        <dt>Arguments</dt>
        <dd>
          <McpArguments args={server.args} />
        </dd>
        <dt>Environment variables</dt>
        <dd className="mcp-text">{server.env_names.join(", ") || "None"}</dd>
        <dt>Copies</dt>
        <dd>{server.shared ? "One shared copy for all projects" : "One per project"}</dd>
        <dt>Enabled</dt>
        <dd>{server.enabled ? "Yes" : "No"}</dd>
        <dt>Tool rules</dt>
        <dd>
          {rules.length > 0 ? (
            <ul aria-label="Tool rules">
              {rules.map(([tool, rule]) => (
                <li className="mcp-text" key={tool}>
                  {tool}: {rule.policy}
                  {rule.read_only && ", read-only"}
                </li>
              ))}
            </ul>
          ) : (
            "None. Every tool asks."
          )}
        </dd>
      </dl>
    </div>
  );
}
