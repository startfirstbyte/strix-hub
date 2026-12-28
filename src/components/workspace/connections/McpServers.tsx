import { useId, useRef, useState } from "react";
import { hub } from "../../../lib/api";
import { loadLastRoom } from "../../../lib/viewMemory";
import { useHubQuery } from "../../../stores/hubQueries";
import McpImportForm from "./McpImportForm";
import McpServerForm from "./McpServerForm";
import McpServerRow from "./McpServerRow";
import { selectedProject, testProjects } from "./mcpServerModel";

/** Live status changes when agents use a server, and each read asks the credential store for a key. */
const POLL_MS = 10_000;

/** Local MCP servers: connect them, see whether they work, and choose what agents may do with them. */
export default function McpServers() {
  const id = useId();
  const servers = useHubQuery(["mcpServers"], hub.mcpServers, POLL_MS);
  const rooms = useHubQuery(["rooms"], hub.rooms, 5000);
  const [adding, setAdding] = useState(false);
  const [chosen, setChosen] = useState<number | null>(null);
  const [lastRoom] = useState(loadLastRoom);
  const [importing, setImporting] = useState(false);
  const importButton = useRef<HTMLButtonElement>(null);
  const addButton = useRef<HTMLButtonElement>(null);

  const projects = testProjects(rooms.data ?? []);
  const project = selectedProject(projects, rooms.data ?? [], chosen, lastRoom);
  const hintId = `${id}-project-hint`;

  function closeForm() {
    setAdding(false);
    addButton.current?.focus();
  }

  return (
    <section className="mcp" aria-labelledby={`${id}-title`}>
      <h2 id={`${id}-title`}>MCP servers</h2>
      <p className="small muted">
        MCP servers are local programs that give agents extra tools, such as code search or control of an app. Agents
        reach them through the strix server, with your Allow, Ask or Block choice for each tool.
      </p>

      {servers.error && (
        <div className="row mcp-wrap" role="alert">
          <span className="small err mcp-text">Could not load MCP servers: {servers.error}</span>
          <button type="button" className="btn-sm" onClick={() => void servers.reload()}>
            Retry
          </button>
        </div>
      )}
      {!servers.data && !servers.error && <p className="small muted" role="status">Loading MCP servers…</p>}
      {servers.data?.length === 0 && <p className="small">No MCP servers yet.</p>}

      {servers.data && servers.data.length > 0 && (
        <>
          <div className="row mcp-wrap small">
            {project && (
              <>
                <label className="row">
                  Test in project
                  <select className="field field-sm" value={project.id}
                    onChange={(event) => setChosen(Number(event.target.value))}>
                    {projects.map((option) => (
                      <option key={option.id} value={option.id}>
                        {option.name}
                      </option>
                    ))}
                  </select>
                </label>
                <span className="muted mcp-text">{project.folder}</span>
              </>
            )}
            {rooms.error && <span className="err mcp-text" role="alert">Could not load projects: {rooms.error}</span>}
            {!project && (
              <span className="muted" id={hintId}>
                {rooms.data
                  ? "Test needs a project. Open a room in a project folder first."
                  : "Test waits for the project list."}
              </span>
            )}
          </div>
          <ul className="mcp-list">
            {servers.data.map((server) => (
              <McpServerRow key={server.id} server={server} project={project} projectHintId={hintId}
                refresh={servers.reload} onRemoved={() => addButton.current?.focus()} />
            ))}
          </ul>
        </>
      )}

      {servers.data && (
        <div className="row mcp-wrap">
          <button ref={addButton} type="button" className="btn mcp-add" aria-expanded={adding}
            onClick={() => setAdding(true)}>
            Add server
          </button>
          <button type="button" className="btn" ref={importButton} aria-expanded={importing}
            onClick={() => setImporting(true)}>Import JSON</button>
        </div>
      )}
      {importing && servers.data && <McpImportForm servers={servers.data} refresh={servers.reload}
        close={() => { setImporting(false); importButton.current?.focus(); }} />}
      {adding && (
        <McpServerForm onClose={closeForm}
          onSave={async (draft) => {
            try {
              await hub.createMcpServer(draft);
            } finally {
              await servers.reload();
            }
          }} />
      )}
    </section>
  );
}
