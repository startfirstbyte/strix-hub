import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import type { McpServerDraft, McpValidServer } from "../../../lib/api";
import McpActionError from "./McpActionError";
import McpArguments from "./McpArguments";
import { draftFrom, formValues, type EnvRow } from "./mcpServerModel";
import { useMcpAction } from "./useMcpAction";

/** Add a server, or edit `server`. A failed save keeps the form and everything typed in it. */
export default function McpServerForm({ server, onSave, onClose }: {
  server?: McpValidServer;
  onSave: (draft: McpServerDraft) => Promise<unknown>;
  /** Called after a save or Cancel. The caller returns focus to what opened the form. */
  onClose: () => void;
}) {
  const id = useId();
  const [form, setForm] = useState(() => formValues(server));
  const [submitted, setSubmitted] = useState(false);
  const save = useMcpAction();
  const nameInput = useRef<HTMLInputElement>(null);
  const addVariable = useRef<HTMLButtonElement>(null);
  useEffect(() => nameInput.current?.focus(), []);

  const { draft, errors } = draftFrom(form, server);
  const shown = submitted ? errors : {};

  const change = (values: Partial<typeof form>) => setForm((current) => ({ ...current, ...values }));
  const changeRow = (key: number, values: Partial<EnvRow>) =>
    setForm((current) => ({
      ...current,
      env: current.env.map((row) => (row.key === key ? { ...row, ...values } : row)),
    }));

  function addRow() {
    setForm((current) => ({
      ...current,
      env: [...current.env, { key: Math.max(-1, ...current.env.map((row) => row.key)) + 1, name: "", value: "" }],
    }));
  }

  function removeRow(key: number) {
    change({ env: form.env.filter((row) => row.key !== key) });
    addVariable.current?.focus();
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    setSubmitted(true);
    if (Object.keys(errors).length > 0) return;
    if (await save.run("Could not save", () => onSave(draft))) onClose();
  }

  const fieldError = (field: keyof typeof shown) =>
    shown[field] && (
      <span className="small err" role="alert" id={`${id}-${field}-error`}>
        {shown[field]}
      </span>
    );
  const described = (field: keyof typeof shown) => ({
    "aria-invalid": Boolean(shown[field]),
    "aria-describedby": shown[field] ? `${id}-${field}-error` : undefined,
  });

  return (
    <form
      className="mcp-form"
      aria-label={server ? `Edit ${server.name}` : "Add MCP server"}
      onSubmit={submit}
      noValidate
    >
      <label className="mcp-field">
        Name
        <input ref={nameInput} className="field" value={form.name} spellCheck={false} autoComplete="off"
          {...described("name")} onChange={(event) => change({ name: event.target.value })} />
      </label>
      {fieldError("name")}
      <label className="mcp-field">
        Command
        <input className="field mono" value={form.command} spellCheck={false} autoComplete="off"
          {...described("command")} onChange={(event) => change({ command: event.target.value })} />
      </label>
      {fieldError("command")}
      <label className="mcp-field">
        Arguments, one per line
        <textarea className="field mono" rows={3} value={form.argsText} spellCheck={false}
          onChange={(event) => change({ argsText: event.target.value })} />
      </label>

      <fieldset className="mcp-env" aria-describedby={shown.env ? `${id}-env-error` : undefined}>
        <legend>Environment variables</legend>
        {form.env.map((row, index) => {
          const label = row.name || `variable ${index + 1}`;
          const saved = server?.env_names.includes(row.name) ?? false;
          const savedId = `${id}-saved-${row.key}`;
          return (
            <div className="row mcp-wrap" key={row.key}>
              <input className="field mono mcp-env-name" value={row.name} placeholder="NAME" spellCheck={false}
                autoComplete="off" aria-label={`Name of variable ${index + 1}`}
                onChange={(event) => changeRow(row.key, { name: event.target.value })} />
              <input type="password" className="field mcp-env-value" value={row.value} autoComplete="new-password"
                placeholder={saved ? "Saved" : "Value"} aria-label={`Value of ${label}`}
                aria-describedby={saved ? savedId : undefined}
                onChange={(event) => changeRow(row.key, { value: event.target.value })} />
              {saved && (
                <span className="small muted" id={savedId}>
                  Saved. Leave blank to keep it.
                </span>
              )}
              <button type="button" className="btn-sm" aria-label={`Remove variable ${label}`}
                onClick={() => removeRow(row.key)}>
                Remove
              </button>
            </div>
          );
        })}
        <button ref={addVariable} type="button" className="btn" onClick={addRow}>
          Add variable
        </button>
      </fieldset>
      {fieldError("env")}

      <label className="row">
        <input type="checkbox" checked={form.shared} onChange={(event) => change({ shared: event.target.checked })} />
        One shared copy for all projects
      </label>
      <span className="small muted">Without it, each project gets its own copy, started in the project folder.</span>

      <section className="mcp-review" aria-labelledby={`${id}-review`}>
        <h4 id={`${id}-review`}>Strix will run</h4>
        <dl>
          <dt>Command</dt>
          <dd>{draft.command ? <code className="mcp-part">{draft.command}</code> : "Not entered"}</dd>
          <dt>Arguments</dt>
          <dd>
            <McpArguments args={draft.args} />
          </dd>
        </dl>
        <p className="small mcp-warning">This program runs with your access, outside the provider sandbox.</p>
        {server && (
          <p className="small muted">
            Changing the command, arguments or environment variable names resets tool permissions.
          </p>
        )}
      </section>

      <McpActionError error={save.error} onDismiss={save.dismiss} />
      <div className="row">
        <button type="submit" className="pri" disabled={save.pending}>
          {save.pending ? "Saving…" : "Save"}
        </button>
        <button type="button" className="btn" disabled={save.pending} onClick={onClose}>
          Cancel
        </button>
      </div>
    </form>
  );
}
