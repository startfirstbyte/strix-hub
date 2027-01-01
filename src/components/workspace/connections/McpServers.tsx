import { useId, useRef, useState } from "react";
import { hub } from "../../../lib/api";
import { loadLastRoom } from "../../../lib/viewMemory";
import { useHubQuery } from "../../../stores/hubQueries";
import McpImportForm from "./McpImportForm";
import McpProposals from "./McpProposals";
import McpServerForm from "./McpServerForm";
import McpServerRow from "./McpServerRow";
import { selectedProject, testProjects, type TestProject } from "./mcpServerModel";

/** Live status changes when agents use a server, and each read asks the credential store for a key. */
const POLL_MS = 10_000;

/** Picks the project Test runs in. The tooltip says which folder that is. */
function TestProjectSelect({ projects, project, onChoose }: {
  projects: TestProject[];
  project: TestProject;
  onChoose: (id: number) => void;
}) {
  return (
    <label className="row small muted">
      Test in
      <select className="field field-sm" value={project.id} title={project.folder}
        onChange={(event) => onChoose(Number(event.target.value))}>
        {projects.map((option) => (
          <option key={option.id} value={option.id}>
            {option.name}
          </option>
        ))}
      </select>
    </label>
  );
}

/** The list is not on screen yet, or its last read failed. */
function ServersReadState({ error, loaded, onRetry }: {
  error: string | null;
  loaded: boolean;
  onRetry: () => void;
}) {
  return (
    <>
      {error && (
        <div className="row mcp-wrap" role="alert">
          <span className="small err mcp-text">Could not load MCP servers: {error}</span>
          <button type="button" className="btn-sm" onClick={onRetry}>
            Retry
          </button>
        </div>
      )}
      {!loaded && !error && <p className="small muted" role="status">Loading MCP servers…</p>}
    </>
  );
}

/** Why Test cannot run, or why the projects offered for it may be out of date. */
function TestProjectNotes({ error, loaded, missing, hintId }: {
  error: string | null;
  loaded: boolean;
  missing: boolean;
  hintId: string;
}) {
  return (
    <>
      {error && (
        <span className="small err mcp-text" role="alert">Could not load projects: {error}</span>
      )}
      {missing && (
        <span className="small muted" id={hintId}>
          {loaded
            ? "Test needs a project. Open a room in a project folder first."
            : "Test waits for the project list."}
        </span>
      )}
    </>
  );
}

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

  const roomList = rooms.data ?? [];
  const projects = testProjects(roomList);
  const project = selectedProject(projects, roomList, chosen, lastRoom);
  const hintId = `${id}-project-hint`;
  const hasServers = Boolean(servers.data?.length);

  function closeForm() {
    setAdding(false);
    addButton.current?.focus();
  }

  return (
    <section className="mcp" aria-labelledby={`${id}-title`}>
      <div className="conn-head">
        <h2 id={`${id}-title`}>MCP servers</h2>
        <div className="conn-head-actions">
          {hasServers && project && (
            <TestProjectSelect projects={projects} project={project} onChoose={setChosen} />
          )}
          {servers.data && (
            <>
              <button type="button" className="btn-sm" ref={importButton} aria-expanded={importing}
                onClick={() => setImporting(true)}>Import JSON</button>
              <button ref={addButton} type="button" className="pri-sm" aria-expanded={adding}
                onClick={() => setAdding(true)}>
                Add server
              </button>
            </>
          )}
        </div>
      </div>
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
      {importing && servers.data && <McpImportForm servers={servers.data} refresh={servers.reload}
        close={() => { setImporting(false); importButton.current?.focus(); }} />}

      <ServersReadState error={servers.error} loaded={Boolean(servers.data)} onRetry={() => void servers.reload()} />
      <McpProposals pollMs={POLL_MS} refreshServers={servers.reload} onClosed={() => addButton.current?.focus()} />
      {servers.data?.length === 0 && (
        <>
          <p className="small muted">
            MCP servers are local programs that give agents extra tools, such as code search or control of an app.
            Agents reach them through the strix server, with your Allow, Ask or Block choice for each tool.
          </p>
          <p className="small">No MCP servers yet.</p>
        </>
      )}

      {hasServers && (
        <TestProjectNotes error={rooms.error} loaded={Boolean(rooms.data)} missing={!project} hintId={hintId} />
      )}
      {servers.data && hasServers && (
        <ul className="conn-box">
          {servers.data.map((server) => (
            <McpServerRow key={server.id} server={server} project={project} projectHintId={hintId}
              refresh={servers.reload} onRemoved={() => addButton.current?.focus()} />
          ))}
        </ul>
      )}
    </section>
  );
}
