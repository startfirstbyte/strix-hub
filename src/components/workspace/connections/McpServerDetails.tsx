import type { McpValidServer } from "../../../lib/api";
import McpProcessLines from "./McpProcessLines";
import McpToolList from "./McpToolList";
import { commandLine, processLines, withToolRules } from "./mcpServerModel";

/**
 * What a server row hides until it is opened. A failed process is shown either way. The tool list stays
 * mounted while hidden, so a pending or failed rule change is not lost.
 */
export default function McpServerDetails({ server, id, open, refresh }: {
  server: McpValidServer;
  id: string;
  open: boolean;
  refresh: () => Promise<unknown>;
}) {
  const command = commandLine(server.command, server.args);
  const failed = server.status.filter((status) => status.state === "failed");
  const tools = withToolRules(server);
  return (
    <>
      {!open && <McpProcessLines lines={processLines({ status: failed })} />}
      <div className="mcp-details" id={id} hidden={!open}>
        <code className="mcp-command cut muted" title={command}>{command}</code>
        {open && <McpProcessLines lines={processLines(server)} />}
        {tools && <McpToolList server={tools} refresh={refresh} />}
      </div>
    </>
  );
}
