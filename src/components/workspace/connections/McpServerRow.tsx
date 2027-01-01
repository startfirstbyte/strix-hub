import { useQueryClient } from "@tanstack/react-query";
import { useEffect, useId, useRef, useState } from "react";
import { hub, type McpServer, type McpValidServer } from "../../../lib/api";
import { Icon } from "../../../lib/icons";
import McpActionError from "./McpActionError";
import McpProcessLines from "./McpProcessLines";
import McpSavedSettings from "./McpSavedSettings";
import McpServerDetails from "./McpServerDetails";
import McpServerForm from "./McpServerForm";
import McpServerSummary from "./McpServerSummary";
import { errorOutputKey, listedTools, serverName, toolCountText, type TestProject } from "./mcpServerModel";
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
        <button ref={cancel} type="button" className="btn-sm" disabled={pending} onClick={onCancel}>
          Cancel
        </button>
        <button type="button" className="btn-sm is-danger" disabled={pending} aria-label={`Remove server ${name}`}
          onClick={onRemove}>
          Remove server
        </button>
      </div>
    </div>
  );
}

/** Test and the enable switch of a usable server. `testHint` names the text that says why Test is off. */
function TestAndEnable({ name, enabled, pending, hasProject, testHint, offHint, onTest, onSetEnabled }: {
  name: string;
  enabled: boolean;
  pending: boolean;
  hasProject: boolean;
  testHint: string | undefined;
  offHint: string | undefined;
  onTest: () => void;
  onSetEnabled: (enabled: boolean) => void;
}) {
  return (
    <>
      <button type="button" className="btn-sm" aria-label={`Test ${name}`} aria-describedby={testHint}
        title={offHint} disabled={pending || !enabled || !hasProject} onClick={onTest}>
        Test
      </button>
      <button type="button" className="switch" role="switch" aria-checked={enabled} aria-label={`Enabled: ${name}`}
        disabled={pending} onClick={() => onSetEnabled(!enabled)}>
        <i />
      </button>
    </>
  );
}

/** What explains a Test button that is off: `testHint` is the id of that text, `offHint` the text for a switched off server. */
function testHints(usable: McpValidServer | null, project: TestProject | null, projectHintId: string, offId: string) {
  const noProjectHint = project ? undefined : projectHintId;
  return {
    testHint: usable?.enabled ? noProjectHint : offId,
    offHint: usable && !usable.enabled ? "Enable the server to test it." : undefined,
  };
}

/** Live status of the row: the running action, else the result of the last test of an enabled server. */
function RowStatus({ pending, tested, usable }: { pending: boolean; tested: Tested; usable: McpValidServer | null }) {
  const count = usable ? (listedTools(usable)?.length ?? 0) : 0;
  return (
    <div role="status" className="small">
      {pending && "Working…"}
      {!pending && tested && usable?.enabled && (
        tested.count
          ? `Test connected in ${tested.project}: ${toolCountText(count)} listed.`
          : `Test connected in ${tested.project}. The tool list could not be read again.`
      )}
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
  const client = useQueryClient();
  const [editing, setEditing] = useState(false);
  const [removing, setRemoving] = useState(false);
  const [tested, setTested] = useState<Tested>(null);
  const [open, setOpen] = useState(false);
  // Edit and Remove sit behind "⋯", which stays open while their form or question does.
  const [more, setMore] = useState(false);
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
        // An output still open from an earlier failure must show this one.
        void client.invalidateQueries({ queryKey: errorOutputKey(server.id) });
        throw reason;
      }
      setTested({ project: project.name, count: await refresh() });
      setOpen(true);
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

  const { testHint, offHint } = testHints(usable, project, projectHintId, `${id}-off`);
  const removeAction = (
    <button ref={removeButton} type="button" className="btn-sm" aria-label={`Remove ${name}`}
      aria-expanded={removing} disabled={action.pending} onClick={() => setRemoving(true)}>
      Remove
    </button>
  );

  return (
    <li className="mcp-server mcp-row" aria-labelledby={`${id}-name`}>
      <div className="mcp-head">
        <McpServerSummary server={server} nameId={`${id}-name`} detailsId={`${id}-details`} open={open}
          onToggle={() => setOpen((shown) => !shown)} />
        <div className="row mcp-controls">
          {usable && (
            <TestAndEnable name={name} enabled={usable.enabled} pending={action.pending} hasProject={project !== null}
              testHint={testHint} offHint={offHint} onTest={() => void test()}
              onSetEnabled={(enabled) => void setEnabled(enabled)} />
          )}
          {/* An invalid server can only be removed, so that needs no menu. */}
          {server.trust === "invalid" ? removeAction : (
            <button type="button" className="btn-sm" aria-label={`More actions for ${name}`} title="Edit · Remove"
              aria-expanded={more} disabled={editing || removing} onClick={() => setMore((shown) => !shown)}>
              {Icon.more(16)}
            </button>
          )}
        </div>
      </div>
      {offHint && <span className="visually-hidden" id={`${id}-off`}>{offHint}</span>}

      {more && (
        <div className="row mcp-wrap mcp-actions">
          {usable && (
            <button ref={editButton} type="button" className="btn-sm" aria-label={`Edit ${name}`}
              aria-expanded={editing} disabled={action.pending} onClick={() => setEditing(true)}>
              Edit
            </button>
          )}
          {removeAction}
        </div>
      )}

      {server.trust === "credential_store_unavailable" && (
        <span className="small muted">Unlock the system credential store to use or change this server.</span>
      )}
      {server.trust === "needs_confirmation" && (
        <>
          {/* Before Confirm, so the settings are read first. */}
          <McpSavedSettings server={server} />
          <button type="button" className="pri-sm mcp-approve" aria-label={`Confirm ${name}`}
            disabled={action.pending} onClick={() => confirm(server)}>
            Confirm
          </button>
        </>
      )}

      {removing && (
        <RemoveQuestion name={name} pending={action.pending} onRemove={() => void remove()}
          onCancel={() => {
            setRemoving(false);
            removeButton.current?.focus();
          }} />
      )}

      <RowStatus pending={action.pending} tested={tested} usable={usable} />
      <McpActionError error={action.error} onDismiss={action.dismiss} />

      {editing && usable && (
        <McpServerForm server={usable} onClose={closeForm}
          onSave={async (draft) => {
            setTested(null);
            await write(() => hub.updateMcpServer(usable.id, draft));
          }} />
      )}
      {server.trust === "invalid"
        ? <McpProcessLines server={server} />
        : <McpServerDetails server={server} id={`${id}-details`} open={open} refresh={refresh} />}
    </li>
  );
}
