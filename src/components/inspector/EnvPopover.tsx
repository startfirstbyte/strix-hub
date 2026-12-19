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
  isLabels?: boolean;
  onReload: () => Promise<void> | void;
  onClose: () => void;
  onMembers: () => void;
  onRoles?: () => void;
}) {
  const { env, code } = props;
  const [filter, setFilter] = useState<"agents" | "all">("all");
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const [link, setLink] = useState("");
  // The "always" copyright rule has been saved for the project (without project_id it is not available).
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
  // eslint-disable-next-line react-hooks/set-state-in-effect -- loads Hub rules; only the no-project reset is synchronous.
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
  const folder = env?.folder;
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
        <div className="row env-head"><h3 className="grow">Environment</h3></div>
        {!env && <p className="muted small">Loading…</p>}
        {env && (
          <>
            {folder && (
              <button className="env-row env-btn btn" title="Open folder" onClick={() => void openPath(folder)}>
                <span className="ic">{Icon.folder()}</span>
                <span className="grow env-ellipsis">
                  {env.project} <span className="muted small">{env.folder}</span>
                </span>
              </button>
            )}
            <div className="env-row" title={git ? `${git.ahead} commits not pushed, ${git.dirty} files changed` : "Not a git repository"}>
              <span className="ic">{Icon.branch()}</span>
              <span className="grow mono env-branch">{git?.branch ?? (git ? "(detached)" : "No git")}</span>
              {git && <span className="small muted">↑{git.ahead} •{git.dirty}</span>}
            </div>
            {git?.repo && (
              <button className="env-row env-btn btn" onClick={() => void openUrl(`https://github.com/${git.repo}`)}>
                <span className="ic">{Icon.link()}</span><span className="grow env-left">{git.repo}</span>
              </button>
            )}
            {!props.isLabels && (
              <button className="env-row env-btn btn" onClick={props.onRoles}>
                <span className="ic">{Icon.file()}</span><span className="grow env-left">Instructions</span>
              </button>
            )}
            <div className="hr" />
            <div className="env-row" title="Fixed part of each agent's context pack: room goal, role instructions">
              <span className="grow">Context</span>
              <span className="small muted">{(env.context.used / 1000).toFixed(1)}k of {env.context.budget / 1000}k</span>
              <span className="bar"><span style={{ width: `${used}%` }} /></span>
            </div>
            <div className="hr" />
            <button className="env-row env-btn btn" onClick={props.onMembers}>
              <span className="grow env-left">Agents</span>
              <span className="small muted">{env.agents_connected} connected</span>
            </button>
            <div className="hr" />
            <div className="row env-head"><h3 className="grow">Permissions</h3></div>
            {rules.length === 0 && <p className="small muted">No saved rules</p>}
            {rules.map((r) => (
              <div key={r.id} className="env-row env-rule-row">
                <span className="grow env-min0">
                  <span className="mono env-rule" title={r.rule}>{r.rule}</span>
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
            <div className="row env-head">
              <h3 className="grow">Changes</h3>
              <button className="btn icon-btn" aria-label="Refresh" title="Refresh git and PRs" disabled={busy} onClick={() => void refresh()}>{Icon.refresh(18)}</button>
            </div>
            {msg && <p className="small err env-msg">{msg}</p>}
            {prs.map((p) => {
              const [color, label] = ciDot(p);
              return (
                <div key={`${p.repo}#${p.number}`} className="pr-row">
                  {prIcon(p)}
                  <button className="btn pr-open"
                    onClick={() => p.url && void openUrl(p.url)}>
                    <span className="title pr-title">{p.title || `PR #${p.number}`}</span>
                    <span className="row small muted pr-meta">
                      #{p.number}<span className="add">+{p.additions}</span><span className="del">−{p.deletions}</span>
                      {p.comments > 0 && <span className="row pr-comments">{Icon.comment(14)}{p.comments}</span>}
                      {p.review === "approved" && <span>approved</span>}
                      {p.review === "changes_requested" && <span className="err">changes requested</span>}
                    </span>
                  </button>
                  <span title={label} aria-label={label} className="pr-dot" style={{ background: color }} />
                </div>
              );
            })}
            {prs.length === 0 && <p className="small muted">No pull requests linked to this room.</p>}
            <form className="row env-gap-top" onSubmit={(e) => { e.preventDefault(); void addPr(); }}>
              <input className="field env-link-field" placeholder="Link a PR: number or URL" value={link} onChange={(e) => setLink(e.target.value)} />
            </form>
            <div className="seg env-gap-top" role="group" aria-label="Filter">
              <button aria-pressed={filter === "all"} onClick={() => setFilter("all")}>All PRs for this room</button>
              <button aria-pressed={filter === "agents"} onClick={() => setFilter("agents")}>Linked by agents</button>
            </div>
          </>
        )}
      </div>
    </>
  );
}
