import { useEffect, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { hub, roleColor } from "../../lib/api";
import { roleListOptions, roleLibraryOptions } from "../../stores/libraryQueries";

/** Roles screen: view and modify the instructions for each role, add new roles. */
export default function Roles() {
  const client = useQueryClient();
  const roleList = useQuery(roleListOptions);
  const roles = roleList.data ?? [];
  const { data: library = [] } = useQuery(roleLibraryOptions);
  const [selectedId, setSelectedId] = useState<number | null>(null);
  const [drafts, setDrafts] = useState<Record<number, string>>({});
  const [saved, setSaved] = useState<{ roleId: number } | null>(null);
  const [newName, setNewName] = useState("");
  const loading = roleList.isPending;
  const writeRole = useMutation({ mutationFn: (write: () => Promise<void>) => write() });
  const busy = writeRole.isPending;
  const error = writeRole.error ?? roleList.error;
  const writing = useRef(false);
  const editorRevision = useRef(0);

  useEffect(() => {
    if (!saved) return;
    const timer = window.setTimeout(() => setSaved(null), 1500);
    return () => window.clearTimeout(timer);
  }, [saved]);

  const current = roles.find((role) => role.id === selectedId) ?? roles[0];
  const text = current ? drafts[current.id] ?? current.instructions : "";

  function run(write: () => Promise<void>) {
    if (loading || writing.current) return;
    writing.current = true;
    writeRole.mutate(write, { onSettled: () => { writing.current = false; } });
  }

  function save() {
    const instructions = text.trim();
    if (!current || !instructions || instructions === current.instructions) return;
    const roleId = current.id;
    run(async () => {
      await hub.updateRole(roleId, instructions);
      await client.cancelQueries({ queryKey: roleListOptions.queryKey });
      client.setQueryData(roleListOptions.queryKey, (list) =>
        list?.map((role) => role.id === roleId ? { ...role, instructions, edited: true } : role),
      );
      setDrafts((drafts) => {
        if (drafts[roleId] !== text) return drafts;
        const next = { ...drafts };
        delete next[roleId];
        return next;
      });
      setSaved({ roleId });
    });
  }

  function addRole(create: () => Promise<{ id: number }>) {
    const revision = editorRevision.current;
    run(async () => {
      const { id } = await create();
      // An initial list read may still be in flight when creation succeeds.
      await Promise.all([
        client.cancelQueries({ queryKey: roleListOptions.queryKey }),
        client.cancelQueries({ queryKey: roleLibraryOptions.queryKey }),
      ]);
      await Promise.all([
        client.invalidateQueries({ queryKey: roleListOptions.queryKey }, { throwOnError: true }),
        client.invalidateQueries({ queryKey: roleLibraryOptions.queryKey }),
      ]);
      if (editorRevision.current === revision) setSelectedId(id);
    });
  }

  function addCustomRole() {
    const name = newName.trim();
    if (!name) return;
    addRole(async () => {
      const created = await hub.createRole(name, `You are ${name}. Describe what this role does, what it owns, and how it reports.`);
      setNewName((latest) => latest === newName ? "" : latest);
      return created;
    });
  }

  return (
    <section className="page" style={{ maxWidth: 1000 }}>
      <h1 style={{ fontSize: 24, fontWeight: 600 }}>Roles</h1>
      <p className="muted" style={{ margin: 0 }}>Each agent gets its role's instructions in its context pack. Changes reach agents on their next turn.</p>
      {error && <p className="small err" role="alert">{String(error)}</p>}
      <div style={{ display: "grid", gridTemplateColumns: "220px minmax(0, 1fr)", gap: 24 }}>
        <div>
          {roles.map((r) => (
            <button key={r.id} className="nav-item" aria-current={r.id === current?.id ? "page" : undefined}
              onClick={() => { editorRevision.current += 1; setSelectedId(r.id); }}>
              <span style={{ color: roleColor(r.name), fontWeight: 500 }}>{r.name}</span>
              <span className="sub">{r.template ? (r.edited ? "Edited template" : "Template") : "Custom"}</span>
            </button>
          ))}
          <form className="row" style={{ marginTop: 12 }} onSubmit={(e) => { e.preventDefault(); addCustomRole(); }}>
            <input className="field" style={{ padding: "6px 10px" }} placeholder="New role name" value={newName} onChange={(e) => setNewName(e.target.value)} />
            <button className="btn" disabled={loading || busy || !newName.trim()}>Add</button>
          </form>
          <h2 style={{ fontSize: 15, margin: "24px 0 8px" }}>Library</h2>
          {library.map((r) => (
            <div key={r.id} className="row" style={{ alignItems: "flex-start", marginBottom: 12 }} title={r.instructions}>
              <div className="grow">
                <div style={{ color: roleColor(r.name), fontWeight: 500 }}>{r.name}</div>
                <div className="small muted">{r.summary}</div>
              </div>
              {r.added
                ? <span className="small muted">Added</span>
                : <button className="btn" disabled={busy} aria-label={`Add ${r.name}`} onClick={() => addRole(() => hub.addLibraryRole(r.id))}>Add</button>}
            </div>
          ))}
        </div>
        {current && (
          <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <h2 style={{ fontSize: 18 }}>@{current.name}</h2>
            <textarea className="field" rows={14} value={text} onChange={(e) => {
              editorRevision.current += 1;
              const value = e.target.value;
              setDrafts((drafts) => ({ ...drafts, [current.id]: value }));
            }} />
            <div className="row">
              <span className="grow" />
              {saved?.roleId === current.id && text.trim() === current.instructions && <span className="small muted">Saved</span>}
              <button className="pri" disabled={busy || !text.trim() || text.trim() === current.instructions} onClick={save}>Save</button>
            </div>
          </div>
        )}
      </div>
    </section>
  );
}
