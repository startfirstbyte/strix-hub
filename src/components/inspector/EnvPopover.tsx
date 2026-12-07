import { useCallback, useEffect, useState } from "react";
import { openPath, openUrl } from "@tauri-apps/plugin-opener";
import { hub, type Env, type PermissionRule, type Pr } from "../../lib/api";
import { Icon } from "../../lib/icons";

function prIcon(p: Pr) {
  if (p.state === "merged") return <span style={{ color: "var(--rev)" }}>{Icon.merge(20)}</span>;
  if (p.state === "closed") return <span style={{ color: "var(--muted)" }}>{Icon.pr(20)}</span>;
  if (p.checks === "fail" || p.conflict) return <span style={{ color: "var(--err)" }}>{Icon.xCircle(20)}</span>;
  return <span style={{ color: "var(--accent)" }}>{Icon.pr(20)}</span>;
}

function ciDot(p: Pr): [string, string] {
  if (p.state === "merged") return ["var(--accent)", "Merged"];
  if (p.state === "closed") return ["var(--muted)", "Closed"];
  if (p.checks === "fail") return ["var(--err)", `Checks failing: ${p.failing}`];
  if (p.checks === "pending") return ["var(--warn)", "Checks running"];
  if (p.checks === "pass") return ["var(--accent)", "Checks passed"];
  return ["var(--line)", "No checks"];
}

export default function EnvPopover(props: {
  code: string;
  env: Env | null;
  projectId?: number | null;
  onReload: () => Promise<void> | void;
  onClose: () => void;
  onMembers: () => void;
  onMemo: () => void;
  onRoles: () => void;
}) {
  const { env, code } = props;
  const [filter, setFilter] = useState<"agents" | "all">("all");
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const [link, setLink] = useState("");
  // Quy tắc quyền "always" đã lưu của dự án (không có project_id thì không lấy được).
  const { projectId } = props;
  const [rules, setRules] = useState<PermissionRule[]>([]);
  const loadRules = useCallback(async () => {
    if (projectId == null) { setRules([]); return; }
    try {
      setRules((await hub.permissionRules(projectId)).filter((r) => r.scope === "always"));
    } catch (e) {
      setMsg(String(e));
    }
  }, [projectId]);
  useEffect(() => { void loadRules(); }, [loadRules]);

  async function revoke(id: number) {
    try {
      await hub.revokePermissionRule(id);
      await loadRules();
    } catch (e) {
      setMsg(String(e));
    }
  }

  const git = env?.git;
  const prs = (env?.prs ?? []).filter((p) => filter === "all" || p.linked_by !== "branch");
  const used = env ? Math.min(100, Math.round((env.context.used / env.context.budget) * 100)) : 0;

  async function refresh() {
    setBusy(true);
    try {
      const e = await hub.refreshEnv(code);
      setMsg(e.warning ? `Could not read PRs: ${e.warning.split("\n")[0]}` : null);
      await props.onReload();
    } catch (e) {
      setMsg(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function toggleSecretary() {
    if (!env) return;
    await hub.setSecretary(code, !env.secretary);
    await props.onReload();
  }

  async function addPr() {
    if (!link.trim()) return;
    try {
      await hub.linkPr(code, link.trim());
      setLink("");
      await refresh();
    } catch (e) {
      setMsg(String(e));
    }
  }

  return (
    <>
      <div className="backdrop" onClick={props.onClose} />
      <div className="popover" role="dialog" aria-label="Environment and changes">
        <div className="row" style={{ minHeight: 32 }}><h3 className="grow">Environment</h3></div>
        {!env && <p className="muted small">Loading…</p>}
        {env && (
          <>
            {env.folder && (
              <button className="env-row btn" style={{ padding: 0, width: "100%" }} title="Open folder" onClick={() => void openPath(env.folder!)}>
                <span className="ic">{Icon.folder()}</span>
                <span className="grow" style={{ textAlign: "left", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                  {env.project} <span className="muted small">{env.folder}</span>
                </span>
              </button>
            )}
            <div className="env-row" title={git ? `${git.ahead} commits not pushed, ${git.dirty} files changed` : "Not a git repository"}>
              <span className="ic">{Icon.branch()}</span>
              <span className="grow mono" style={{ fontSize: 15 }}>{git?.branch ?? (git ? "(detached)" : "No git")}</span>
              {git && <span className="small muted">↑{git.ahead} •{git.dirty}</span>}
            </div>
            {git?.repo && (
              <button className="env-row btn" style={{ padding: 0, width: "100%" }} onClick={() => void openUrl(`https://github.com/${git.repo}`)}>
                <span className="ic">{Icon.link()}</span><span className="grow" style={{ textAlign: "left" }}>{git.repo}</span>
              </button>
            )}
            <button className="env-row btn" style={{ padding: 0, width: "100%" }} onClick={props.onRoles}>
              <span className="ic">{Icon.file()}</span><span className="grow" style={{ textAlign: "left" }}>Instructions</span>
            </button>
            <button className="env-row btn" style={{ padding: 0, width: "100%" }} onClick={props.onMemo}>
              <span className="ic">{Icon.file()}</span><span className="grow" style={{ textAlign: "left" }}>Memory</span>
              <span className="small muted">{env.memory_items} notes</span>
            </button>
            <div className="env-row">
              <span className="ic">{Icon.comment()}</span><label className="grow" htmlFor="sec">Secretary</label>
              <button id="sec" role="switch" aria-checked={env.secretary} className="switch" onClick={() => void toggleSecretary()}
                style={{ background: env.secretary ? "var(--accent)" : "var(--line)" }}>
                <span style={{ left: env.secretary ? 21 : 3 }} />
              </button>
            </div>
            <div className="hr" />
            <div className="env-row" title="Fixed part of each agent's context pack: summary, notes, memory, role instructions">
              <span className="grow">Context</span>
              <span className="small muted">{(env.context.used / 1000).toFixed(1)}k of {env.context.budget / 1000}k</span>
              <span className="bar"><span style={{ width: `${used}%` }} /></span>
            </div>
            <div className="hr" />
            <button className="env-row btn" style={{ padding: 0, width: "100%" }} onClick={props.onMembers}>
              <span className="grow" style={{ textAlign: "left" }}>Agents</span>
              <span className="small muted">{env.agents_connected} connected</span>
            </button>
            <div className="hr" />
            <div className="row" style={{ minHeight: 32 }}><h3 className="grow">Permissions</h3></div>
            {rules.length === 0 && <p className="small muted">No saved rules</p>}
            {rules.map((r) => (
              <div key={r.id} className="env-row" style={{ gap: 8 }}>
                <span className="grow" style={{ minWidth: 0 }}>
                  <span className="mono" style={{ display: "block", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }} title={r.rule}>{r.rule}</span>
                  <span className="small muted">
                    {r.provider === "antigravity"
                      ? "Antigravity, applies to all Antigravity sessions on this computer"
                      : r.role ? `Claude, only agents with the ${r.role} role` : "Claude, all agents in this project"}
                  </span>
                </span>
                <button className="btn" onClick={() => void revoke(r.id)} aria-label={`Revoke ${r.rule}`}>Revoke</button>
              </div>
            ))}
            <div className="hr" />
            <div className="row" style={{ minHeight: 32 }}>
              <h3 className="grow">Changes</h3>
              <button className="btn icon-btn" aria-label="Refresh" title="Refresh git and PRs" disabled={busy} onClick={() => void refresh()}>{Icon.refresh(18)}</button>
            </div>
            {msg && <p className="small err" style={{ margin: "0 0 6px" }}>{msg}</p>}
            {prs.map((p) => {
              const [color, label] = ciDot(p);
              return (
                <div key={`${p.repo}#${p.number}`} className="pr-row">
                  {prIcon(p)}
                  <button className="btn" style={{ padding: 0, minHeight: 0, display: "block", textAlign: "left", minWidth: 0 }}
                    onClick={() => p.url && void openUrl(p.url)}>
                    <span className="title" style={{ display: "block", color: "var(--ink)" }}>{p.title || `PR #${p.number}`}</span>
                    <span className="row small muted" style={{ gap: 8 }}>
                      #{p.number}<span className="add">+{p.additions}</span><span className="del">−{p.deletions}</span>
                      {p.comments > 0 && <span className="row" style={{ gap: 3 }}>{Icon.comment(14)}{p.comments}</span>}
                      {p.review === "approved" && <span>approved</span>}
                      {p.review === "changes_requested" && <span className="err">changes requested</span>}
                    </span>
                  </button>
                  <span title={label} aria-label={label} style={{ width: 8, height: 8, borderRadius: "50%", background: color, marginTop: 8 }} />
                </div>
              );
            })}
            {prs.length === 0 && <p className="small muted">No pull requests linked to this room.</p>}
            <form className="row" style={{ marginTop: 8 }} onSubmit={(e) => { e.preventDefault(); void addPr(); }}>
              <input className="field" style={{ padding: "6px 10px" }} placeholder="Link a PR: number or URL" value={link} onChange={(e) => setLink(e.target.value)} />
            </form>
            <div className="seg" role="group" aria-label="Filter" style={{ marginTop: 8 }}>
              <button aria-pressed={filter === "all"} onClick={() => setFilter("all")}>All PRs for this room</button>
              <button aria-pressed={filter === "agents"} onClick={() => setFilter("agents")}>Linked by agents</button>
            </div>
          </>
        )}
      </div>
    </>
  );
}
