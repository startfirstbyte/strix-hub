import { useEffect, useId, useRef, useState } from "react";
import { hub, type McpServer, type McpValidServer } from "../../../lib/api";
import McpActionError from "./McpActionError";
import McpSavedSettings from "./McpSavedSettings";
import McpServerForm from "./McpServerForm";
import McpToolList from "./McpToolList";
import { commandLine, listedTools, processLines, serverName, serverStateText, type TestProject } from "./mcpServerModel";
import { useMcpAction } from "./useMcpAction";

/** `count` is false when the list could not be read again after the test. */
type Tested = { project: string; count: boolean } | null;

/** Inline question before a server and its secrets are removed. Focus starts on Cancel. */
function RemoveQuestion({ name, pending, onCancel, onRemove }: {
  name: string;
  pending: boolean;
  onCancel: () => void;
  onRemove: () => void;
}) {
  const id = useId();
  const cancel = useRef<HTMLButtonElement>(null);
  useEffect(() => cancel.current?.focus(), []);
  return (
    <div className="mcp-confirm" role="group" aria-labelledby={id}>
      <p className="small" id={id}>
        Remove {name}? This stops the server and deletes its saved secrets.
      </p>
      <div className="row">
        <button ref={cancel} type="button" className="btn" disabled={pending} onClick={onCancel}>
          Cancel
        </button>
        <button type="button" className="btn mcp-danger" disabled={pending} aria-label={`Remove server ${name}`}
          onClick={onRemove}>
          Remove server
        </button>
      </div>
    </div>
  );
}

export default function McpServerRow({ server, project, projectHintId, refresh, onRemoved }: {
  server: McpServer;
  /** Where Test runs the server; `null` while no project is available. */
  project: TestProject | null;
  /** Id of the text that says why there is no project. */
  projectHintId: string;
  /** Read the servers again; resolves to whether the new list is on screen. */
  refresh: () => Promise<boolean>;
  onRemoved: () => void;
}) {
  const id = useId();
  const action = useMcpAction();
  const [editing, setEditing] = useState(false);
  const [removing, setRemoving] = useState(false);
  const [tested, setTested] = useState<Tested>(null);
  const editButton = useRef<HTMLButtonElement>(null);
  const removeButton = useRef<HTMLButtonElement>(null);
  const name = serverName(server);
  // Only these can be enabled, tested, edited and have their tool rules changed.
  const usable = server.trust === "trusted" ? server : null;

  /** Write, then show what the Hub now holds, also when the write failed. */
  async function write(work: () => Promise<unknown>) {
    try {
      await work();
    } finally {
      await refresh();
    }
  }

  async function test() {
    if (!project) return;
    setTested(null);
    await action.run("Could not test", async () => {
      try {
        await hub.testMcpServer(server.id, project.id);
      } catch (reason) {
        await refresh();
        throw reason;
      }
      setTested({ project: project.name, count: await refresh() });
    });
  }

  async function setEnabled(enabled: boolean) {
    setTested(null);
    const saved = await action.run(enabled ? "Could not enable" : "Could not disable", () =>
      write(() => hub.setMcpServerEnabled(server.id, enabled)),
    );
    if (saved && enabled) await test();
  }

  function confirm(current: McpValidServer) {
    void action.run("Could not confirm", () => write(() => hub.confirmMcpServer(current.id, current.digest)));
  }

  async function remove() {
    if (await action.run("Could not remove", () => write(() => hub.deleteMcpServer(server.id)))) onRemoved();
  }

  function closeForm() {
    setEditing(false);
    editButton.current?.focus();
  }

  const testHint = !usable?.enabled ? `${id}-off` : project ? undefined : projectHintId;
  const count = usable ? (listedTools(usable)?.length ?? 0) : 0;

  return (
    <li className="mcp-server" aria-labelledby={`${id}-name`}>
      <div className="mcp-summary">
        <h3 id={`${id}-name`} className="mcp-text">{name}</h3>
        {server.trust !== "invalid" && (
          <code className="mcp-part muted">{commandLine(server.command, server.args)}</code>
        )}
        <span className="small">{serverStateText(server)}</span>
        {processLines(server).map((line) => (
          <span className="small muted mcp-text" key={line.folder}>
            {line.text}
            {line.error && <span className="err">: {line.error}</span>}
          </span>
        ))}
        {server.trust === "credential_store_unavailable" && (
          <span className="small muted">Unlock the system credential store to use or change this server.</span>
        )}
      </div>

      {/* Before Confirm, so the settings are read first. */}
      {server.trust === "needs_confirmation" && <McpSavedSettings server={server} />}

      <div className="row mcp-wrap">
        {usable && (
          <>
            <span className="row small">
              <button type="button" className="switch" role="switch" aria-checked={usable.enabled}
                aria-label={`Enabled: ${name}`} disabled={action.pending}
                onClick={() => void setEnabled(!usable.enabled)}>
                <i />
              </button>
              <span aria-hidden="true">Enabled</span>
            </span>
            <button type="button" className="btn" aria-label={`Test ${name}`} aria-describedby={testHint}
              disabled={action.pending || !usable.enabled || !project} onClick={() => void test()}>
              Test
            </button>
            <button ref={editButton} type="button" className="btn" aria-label={`Edit ${name}`}
              aria-expanded={editing} disabled={action.pending} onClick={() => setEditing(true)}>
              Edit
            </button>
          </>
        )}
        {server.trust === "needs_confirmation" && (
          <button type="button" className="pri" aria-label={`Confirm ${name}`} disabled={action.pending}
            onClick={() => confirm(server)}>
            Confirm
          </button>
        )}
        <button ref={removeButton} type="button" className="btn" aria-label={`Remove ${name}`}
          aria-expanded={removing} disabled={action.pending} onClick={() => setRemoving(true)}>
          Remove
        </button>
      </div>
      {usable && !usable.enabled && (
        <span className="small muted" id={`${id}-off`}>Enable the server to test it.</span>
      )}

      {removing && (
        <RemoveQuestion name={name} pending={action.pending} onRemove={() => void remove()}
          onCancel={() => {
            setRemoving(false);
            removeButton.current?.focus();
          }} />
      )}

      <div role="status" className="small">
        {action.pending && "Working…"}
        {!action.pending && tested && usable?.enabled && (
          tested.count
            ? `Test connected in ${tested.project}: ${count} ${count === 1 ? "tool" : "tools"} listed.`
            : `Test connected in ${tested.project}. The tool list could not be read again.`
        )}
      </div>
      <McpActionError error={action.error} onDismiss={action.dismiss} />

      {editing && usable && (
        <McpServerForm server={usable} onClose={closeForm}
          onSave={async (draft) => {
            setTested(null);
            await write(() => hub.updateMcpServer(usable.id, draft));
          }} />
      )}
      {(server.trust === "trusted" || server.trust === "credential_store_unavailable") && (
        <McpToolList server={server} refresh={refresh} />
      )}
    </li>
  );
}
