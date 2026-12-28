import { useEffect, useRef, useState } from "react";
import { hub, type McpServer } from "../../../lib/api";
import McpArguments from "./McpArguments";
import { commandLine } from "./mcpServerModel";
import { initialChoice, parseImport, planImport, type Choice } from "./mcpImportModel";
import { useMcpAction } from "./useMcpAction";

type Row = ReturnType<typeof planImport>[number];

function ImportRow({ row, change, outcome }: {
  row: Row;
  change: (choice: Choice) => void;
  outcome?: string;
}) {
  const { item, choice, error, target, replace } = row;
  const label = item.source || "(empty name)";
  if ("reason" in item) return <li className="mcp-text">{label} — Not imported. {item.reason}</li>;
  const { command, args, env } = item.draft;
  return (
    <li className="mcp-server">
      <label className="row mcp-text">
        <input type="checkbox" checked={choice.selected} aria-label={`Import ${label}`}
          onChange={() => change({ name: choice.name, selected: !choice.selected })} />
        {label}
      </label>
      <code className="mcp-part">{commandLine(command, args)}</code>
      <McpArguments args={args} />
      <span className="small mcp-text">Environment names: {Object.keys(env).join(", ") || "None"}</span>
      {!!item.ignored.length && <span className="small mcp-text">Ignored: {item.ignored.join(", ")}</span>}
      <div className="row mcp-wrap">
        <label className="row">Rename
          <input className="field" aria-label={`Rename ${label}`} value={choice.name}
            onChange={(event) => change({ selected: true, name: event.target.value })} />
        </label>
        <button type="button" className="btn-sm" aria-label={`Skip ${label}`}
          onClick={() => change({ selected: false, name: choice.name })}>Skip</button>
        {target && <button type="button" className="btn-sm" aria-pressed={replace !== undefined}
          aria-label={`Replace ${choice.name} with ${label}`}
          onClick={() => change(replace !== undefined ? { selected: false, name: choice.name } :
            { selected: true, name: choice.name, replaceDigest: target.digest })}>Replace</button>}
      </div>
      {replace !== undefined && <p className="small mcp-warning">
        Replacing {choice.name} overwrites its environment and keeps its enabled and sharing settings.
        Tool permissions reset only if the command, arguments or variable names change.
      </p>}
      {error && <span className="small mcp-text">{error}</span>}
      {!choice.selected && <span className="small muted">Skipped</span>}
      {outcome && <span role="alert">{outcome}</span>}
    </li>
  );
}

export default function McpImportForm({ servers, refresh, close }: {
  servers: McpServer[];
  refresh: () => Promise<boolean>;
  close: () => void;
}) {
  const input = useRef<HTMLTextAreaElement>(null);
  const [text, setText] = useState("");
  const [entries, setEntries] = useState<ReturnType<typeof parseImport>>([]);
  const [choices, setChoices] = useState<Choice[]>([]);
  const [error, setError] = useState("");
  const [saved, setSaved] = useState<string[]>([]);
  const [failed, setFailed] = useState(new Map<string, string>());
  const action = useMcpAction();
  useEffect(() => input.current?.focus(), []);
  const rows = planImport(entries, choices, servers);
  const blocked = rows.some(({ choice, item, error }) => choice.selected && "draft" in item && error);

  function preview() {
    try {
      const items = parseImport(text);
      setEntries(items);
      setChoices(items.map(({ source }) => initialChoice(source, servers)));
      setError("");
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : "Invalid JSON.");
    }
  }

  async function save() {
    const completed = new Set<Row>();
    const failures = new Map<string, string>();
    for (const row of rows) {
      if (!row.draft) continue;
      try {
        if (row.replace === undefined) await hub.createMcpServer(row.draft);
        else await hub.updateMcpServer(row.replace, row.draft);
        completed.add(row);
      } catch (reason) {
        const message = reason instanceof Error ? reason.message : String(reason);
        failures.set(row.item.source, `Import failed: ${message}`);
      }
    }
    await refresh();
    const remaining = rows.filter((row) => !completed.has(row));
    setEntries(remaining.map((row) => row.item));
    setChoices(remaining.map((row) => row.choice));
    setFailed(failures);
    setSaved((prior) => [...prior, ...Array.from(completed, (row) => row.choice.name)]);
    if (completed.size) setText("");
    if (!failures.size) close();
  }

  return (
    <section className="mcp-form" aria-label="Import MCP servers">
      <fieldset className="mcp-env mcp-import" disabled={action.pending}>
        <legend>Import MCP servers</legend>
        {!saved.length && <>
          <label className="mcp-field">Paste mcpServers JSON
            <textarea ref={input} className="field mono" rows={5} value={text} spellCheck={false}
              autoComplete="off" onChange={(event) => {
                setText(event.target.value);
                setEntries([]);
                setError("");
                setFailed(new Map());
              }} />
          </label>
          <button type="button" className="btn" onClick={preview}>Preview</button>
        </>}
        {(error || action.error) && <p role="alert">{error || action.error}</p>}
        {!!saved.length && <p role="status">Imported: {saved.join(", ")}</p>}
        {!!rows.length && <>
          <p className="small mcp-warning">Local programs run with your access outside the provider sandbox.
            New servers start off. Their tools start at Ask without read-only access.
            Strix ignores approval and enablement settings. Each new server runs separately per project.</p>
          <ul className="mcp-list">
            {rows.map((row, index) => <ImportRow key={row.item.source} row={row}
              outcome={failed.get(row.item.source)}
              change={(choice) => setChoices(choices.map((old, i) => i === index ? choice : old))} />)}
          </ul>
          <button type="button" className="pri" disabled={blocked || !rows.some((row) => row.draft)}
            onClick={() => void action.run("Import failed", save)}>Import selected</button>
        </>}
        <button type="button" className="btn" onClick={close}>Cancel import</button>
      </fieldset>
    </section>
  );
}
