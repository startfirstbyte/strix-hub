import { useId, useState, type FormEvent } from "react";
import { hub, type McpServerProposal } from "../../../lib/api";
import { useHubQuery } from "../../../stores/hubQueries";
import McpActionError from "./McpActionError";
import McpArguments from "./McpArguments";
import { commandLine } from "./mcpServerModel";
import { useMcpAction } from "./useMcpAction";

/**
 * One suggested server. Review shows everything Add server sends, apart from the values the user
 * types here. A proposal never changes, so what is on screen is what is sent.
 */
function McpProposalCard({ proposal, refreshServers, refreshProposals, onClosed }: {
  proposal: McpServerProposal;
  refreshServers: () => Promise<boolean>;
  refreshProposals: () => Promise<boolean>;
  /** Called once the suggestion is dismissed, so focus can move to a control that stays. */
  onClosed: () => void;
}) {
  const id = useId();
  const { name, command, args, env_names: envNames, shared } = proposal;
  const [open, setOpen] = useState(false);
  // Aligned with `env_names`. A name is outside text, so it is not used as an object key here.
  const [values, setValues] = useState(() => envNames.map(() => ""));
  // The server exists but the suggestion may still be listed: a second add must not happen.
  const [added, setAdded] = useState(false);
  const action = useMcpAction();
  const line = commandLine(command, args);
  const refreshBoth = () => Promise.all([refreshServers(), refreshProposals()]);

  async function add(event: FormEvent) {
    event.preventDefault();
    if (added || values.includes("")) return;
    const env = Object.fromEntries(envNames.map((variable, index) => [variable, values[index]]));
    const created = await action.run("Could not add the server", async () => {
      try {
        await hub.createMcpServer({ name, command, args, shared, env });
      } catch (reason) {
        await refreshBoth();
        throw reason;
      }
    });
    if (!created) return;
    setAdded(true);
    setValues(envNames.map(() => ""));
    const dismissed = await action.run("The server was added, but this suggestion could not be dismissed", () =>
      hub.dismissMcpServerProposal(proposal.id),
    );
    await refreshBoth();
    if (dismissed) onClosed();
  }

  async function dismiss() {
    const dismissed = await action.run("Could not dismiss", async () => {
      try {
        await hub.dismissMcpServerProposal(proposal.id);
      } finally {
        await refreshProposals();
      }
    });
    if (dismissed) onClosed();
  }

  return (
    <li className="mcp-proposal" aria-labelledby={`${id}-name`}>
      <div className="mcp-head">
        <span className="chip">{proposal.proposed_by} suggests</span>
        <h3 id={`${id}-name`} className="mcp-title mcp-text">{name}</h3>
        <code className="xs muted cut mcp-proposal-command" title={line}>{line}</code>
        <div className="row mcp-controls">
          <button type="button" className="btn-sm" aria-label={`Dismiss ${name}`} disabled={action.pending}
            onClick={() => void dismiss()}>
            Dismiss
          </button>
          <button type="button" className="pri-sm" aria-label={`Review ${name}`} aria-expanded={open}
            aria-controls={`${id}-review`} onClick={() => setOpen((shown) => !shown)}>
            Review
          </button>
        </div>
      </div>
      <form className="mcp-proposal-body" id={`${id}-review`} hidden={!open} onSubmit={add} noValidate>
        <blockquote className="small mcp-text">“{proposal.reason}”</blockquote>
        <dl className="small">
          <dt>Command</dt>
          <dd>
            <code className="mcp-part">{command}</code>
          </dd>
          <dt>Arguments</dt>
          <dd>
            <McpArguments args={args} />
          </dd>
          <dt>Copies</dt>
          <dd>{shared ? "one shared copy" : "one per project"}</dd>
          {envNames.map((variable, index) => (
            <div className="mcp-proposal-variable" key={variable}>
              <dt>
                <label htmlFor={`${id}-value-${index}`}>
                  <code className="mcp-part">{variable}</code>
                </label>
              </dt>
              <dd>
                <input id={`${id}-value-${index}`} type="password" className="field" value={values[index]}
                  placeholder="You type the value" autoComplete="new-password" disabled={action.pending || added}
                  aria-label={`Value of ${variable} for ${name}`}
                  onChange={(event) => {
                    const { value } = event.target;
                    setValues((current) => current.map((old, at) => (at === index ? value : old)));
                  }} />
              </dd>
            </div>
          ))}
        </dl>
        <p className="small mcp-warning">This program runs with your access, outside the provider sandbox.</p>
        <div className="row mcp-wrap">
          <button type="submit" className="pri-sm" aria-label={`Add server ${name}`}
            disabled={action.pending || added || values.includes("")}>
            Add server
          </button>
          <span className="xs muted">Added off. Every tool starts at Ask.</span>
        </div>
      </form>
      <div role="status" className="small">
        {action.pending && "Working…"}
        {!action.pending && added && `${name} was added. Dismiss this suggestion.`}
      </div>
      <McpActionError error={action.error} onDismiss={action.dismiss} />
    </li>
  );
}

/** MCP servers that agents suggest. Nothing is saved or run until the user adds one. */
export default function McpProposals({ pollMs, refreshServers, onClosed }: {
  pollMs: number;
  refreshServers: () => Promise<boolean>;
  onClosed: () => void;
}) {
  const proposals = useHubQuery(["mcpServerProposals"], hub.mcpServerProposals, pollMs);
  return (
    <>
      {proposals.error && (
        <div className="row mcp-wrap" role="alert">
          <span className="small err mcp-text">Could not load MCP server suggestions: {proposals.error}</span>
          <button type="button" className="btn-sm" aria-label="Retry loading suggestions"
            onClick={() => void proposals.reload()}>
            Retry
          </button>
        </div>
      )}
      {!proposals.data && !proposals.error && <p className="small muted" role="status">Loading suggestions…</p>}
      {Boolean(proposals.data?.length) && (
        <ul className="mcp-proposals" aria-label="Suggested MCP servers">
          {proposals.data?.map((proposal) => (
            <McpProposalCard key={proposal.id} proposal={proposal} refreshServers={refreshServers}
              refreshProposals={proposals.reload} onClosed={onClosed} />
          ))}
        </ul>
      )}
    </>
  );
}
