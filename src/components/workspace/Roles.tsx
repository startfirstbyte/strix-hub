import { useEffect, useState } from "react";
import { hub, roleColor, type LibraryRole, type Role } from "../../lib/api";

/** Roles screen: view and modify the instructions for each role, add new roles. */
export default function Roles() {
  const [roles, setRoles] = useState<Role[]>([]);
  const [library, setLibrary] = useState<LibraryRole[]>([]);
  const [sel, setSel] = useState<number | null>(null);
  const [text, setText] = useState("");
  const [saved, setSaved] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [newName, setNewName] = useState("");

  async function load(select?: number) {
    try {
      const [rs, lib] = await Promise.all([hub.roles(), hub.roleLibrary().catch(() => [])]);
      setRoles(rs);
      setLibrary(lib);
      const r = rs.find((x) => x.id === (select ?? sel)) ?? rs[0];
      if (r) { setSel(r.id); setText(r.instructions); }
    } catch (e) {
      setError(String(e));
    }
  }
  useEffect(() => { void load(); // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const current = roles.find((r) => r.id === sel);

  async function save() {
    if (!current) return;
    setError(null);
    try {
      await hub.updateRole(current.id, text);
      setSaved(true);
      setTimeout(() => setSaved(false), 1500);
      await load(current.id);
    } catch (e) {
      setError(String(e));
    }
  }

  async function add() {
    setError(null);
    try {
      const { id } = await hub.createRole(newName.trim(), `You are ${newName.trim()}. Describe what this role does, what it owns, and how it reports.`);
      setNewName("");
      await load(id);
    } catch (e) {
      setError(String(e));
    }
  }

  async function addFromLibrary(libraryId: string) {
    setError(null);
    try {
      const { id } = await hub.addLibraryRole(libraryId);
      await load(id);
    } catch (e) {
      setError(String(e));
    }
  }

  return (
    <section className="page" style={{ maxWidth: 1000 }}>
      <h1 style={{ fontSize: 24, fontWeight: 600 }}>Roles</h1>
      <p className="muted" style={{ margin: 0 }}>Each agent gets its role's instructions in its context pack. Changes reach agents on their next turn.</p>
      <div style={{ display: "grid", gridTemplateColumns: "220px minmax(0, 1fr)", gap: 24 }}>
        <div>
          {roles.map((r) => (
            <button key={r.id} className="nav-item" aria-current={r.id === sel ? "page" : undefined}
              onClick={() => { setSel(r.id); setText(r.instructions); }}>
              <span style={{ color: roleColor(r.name), fontWeight: 500 }}>{r.name}</span>
              <span className="sub">{r.template ? (r.edited ? "Edited template" : "Template") : "Custom"}</span>
            </button>
          ))}
          <form className="row" style={{ marginTop: 12 }} onSubmit={(e) => { e.preventDefault(); void add(); }}>
            <input className="field" style={{ padding: "6px 10px" }} placeholder="New role name" value={newName} onChange={(e) => setNewName(e.target.value)} />
            <button className="btn" disabled={!newName.trim()}>Add</button>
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
                : <button className="btn" aria-label={`Add ${r.name}`} onClick={() => void addFromLibrary(r.id)}>Add</button>}
            </div>
          ))}
        </div>
        {current && (
          <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <h2 style={{ fontSize: 18 }}>@{current.name}</h2>
            <textarea className="field" rows={14} value={text} onChange={(e) => setText(e.target.value)} />
            <div className="row">
              {error && <span className="small err">{error}</span>}
              <span className="grow" />
              {saved && <span className="small muted">Saved</span>}
              <button className="pri" disabled={text.trim() === current.instructions} onClick={() => void save()}>Save</button>
            </div>
          </div>
        )}
      </div>
    </section>
  );
}
