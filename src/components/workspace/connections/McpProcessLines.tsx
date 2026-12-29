import type { processLines } from "./mcpServerModel";

export default function McpProcessLines({ lines }: { lines: ReturnType<typeof processLines> }) {
  return lines.map((line) => (
    <span className="small muted mcp-text" key={line.folder}>
      {line.text}
      {line.error && <span className="err">: {line.error}</span>}
    </span>
  ));
}
