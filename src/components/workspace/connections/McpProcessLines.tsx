import type { McpServer } from "../../../lib/api";
import McpErrorOutput from "./McpErrorOutput";
import { processLines, serverName } from "./mcpServerModel";

/** One line per process, or only the failed ones. A failed process also offers what it wrote to stderr. */
export default function McpProcessLines({ server, failedOnly = false }: { server: McpServer; failedOnly?: boolean }) {
  return processLines(server)
    .filter((line) => line.error !== null || !failedOnly)
    .map((line) => (
      <div className="mcp-process" key={line.folder}>
        <span className="small muted mcp-text">
          {line.text}
          {line.error && <span className="err">: {line.error}</span>}
        </span>
        {line.error && <McpErrorOutput serverId={server.id} name={serverName(server)} folder={line.folder} />}
      </div>
    ));
}
