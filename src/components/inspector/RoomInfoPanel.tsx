import { useCallback, useEffect, useId, useRef, useState, type FormEvent, type KeyboardEvent } from "react";
import { openPath, openUrl } from "@tauri-apps/plugin-opener";
import { hub, type Env, type PermissionRule } from "../../lib/api";
import { Icon } from "../../lib/icons";
import PullRequests from "./PullRequests";

function EnvironmentSection({ env }: { env: Env }) {
  const { folder, git } = env;
  return (
    <section className="side-section">
      <div className="side-section-head"><h3>Environment</h3></div>
      {folder && (
        <button type="button" className="side-row" title={`Open ${folder}`} onClick={() => void openPath(folder)}>
          {Icon.folder(16)}
          <span className="side-row-main">{env.project}<span className="side-row-sub side-row-clip">{folder}</span></span>
        </button>
      )}
      <div className="side-row">
        {Icon.branch(16)}
        {git ? (
          <span className="side-row-main">
            <span className="mono">{git.branch ?? "(detached)"}</span>
            <span className="side-row-sub">{git.ahead} to push, {git.dirty} changed</span>
          </span>
        ) : <span className="side-row-main">Not a git repository</span>}
      </div>
      {git?.repo && (
        <button type="button" className="side-row" title="Open on GitHub" onClick={() => void openUrl(`https://github.com/${git.repo}`)}>
          {Icon.link(16)}<span className="side-row-main">{git.repo}</span>
        </button>
      )}
    </section>
  );
}

function LinkPrForm({ code, pending, onPending, onLinked }: {
  code: string;
  pending: boolean;
  onPending: (pending: boolean) => void;
  onLinked: () => Promise<void>;
}) {
  const [text, setText] = useState("");
  const [error, setError] = useState<string | null>(null);
  const pendingRef = useRef(false);
  const inputId = useId();
  const errorId = useId();

  async function submit(event: FormEvent) {
    event.preventDefault();
    const pr = text.trim();
    if (!pr || pendingRef.current) return;
    pendingRef.current = true;
    onPending(true);
    setError(null);
    try {
      await hub.linkPr(code, pr);
      await onLinked();
    } catch (e) {
      setError(String(e));
    } finally {
      pendingRef.current = false;
      onPending(false);
    }
  }

  return (
    <form className="field-group side-link" onSubmit={(event) => void submit(event)}>
      <label className="small" htmlFor={inputId}>Link a pull request</label>
      <input id={inputId} type="text" className="field field-sm" placeholder="Number or URL" value={text} readOnly={pending} autoFocus
        aria-invalid={error ? true : undefined} aria-describedby={error ? errorId : undefined}
        onChange={(event) => { setText(event.target.value); setError(null); }} />
      {error && <span className="small err" id={errorId} role="alert">{error}</span>}
    </form>
  );
}

function ChangesSection({ code, env, onReload }: { code: string; env: Env; onReload: () => Promise<void> }) {
  const [refreshing, setRefreshing] = useState(false);
  // `undefined` until a refresh here has answered; until then the warning of the loaded env applies.
  const [failure, setFailure] = useState<string | null | undefined>(undefined);
  const inFlight = useRef<Promise<void> | null>(null);
  const [linking, setLinking] = useState(false);
  // Held here because closing the form during a link would drop its duplicate-submit guard.
  const [linkPending, setLinkPending] = useState(false);
  const linkToggle = useRef<HTMLButtonElement>(null);
  const problem = (failure === undefined ? env.warning : failure)?.split("\n")[0];

  async function readPrs() {
    setRefreshing(true);
    try {
      const refreshed = await hub.refreshEnv(code);
      setFailure(refreshed.warning || null);
      await onReload();
    } catch (e) {
      setFailure(String(e));
    } finally {
      inFlight.current = null;
      setRefreshing(false);
    }
  }

  function refresh() {
    inFlight.current ??= readPrs();
    return inFlight.current;
  }

  async function finishLink() {
    // A refresh that started before the link may not include the new PR.
    await inFlight.current;
    await refresh();
    // Removing a focused field would leave Escape with nowhere to reach the panel from.
    if (document.activeElement?.closest(".side-link")) linkToggle.current?.focus();
    setLinking(false);
  }

  return (
    <section className="side-section">
      <div className="side-section-head">
        <h3>Changes</h3>
        <button ref={linkToggle} type="button" className="btn icon-btn-sm" aria-label="Link a pull request" title="Link a pull request"
          aria-expanded={linking} aria-disabled={linkPending || undefined}
          onClick={() => { if (!linkPending) setLinking(!linking); }}>{Icon.plus(16)}</button>
        <button type="button" className="btn icon-btn-sm" aria-label="Refresh changes" title="Refresh git and PRs"
          disabled={refreshing} onClick={() => void refresh()}>{Icon.refresh(16)}</button>
      </div>
      {linking && <LinkPrForm code={code} pending={linkPending} onPending={setLinkPending} onLinked={finishLink} />}
      {problem && (
        <div className="side-alert small" role="alert">
          <span>Could not read pull requests: {problem}</span>
          <button type="button" className="btn-sm" disabled={refreshing} onClick={() => void refresh()}>Try again</button>
        </div>
      )}
      <PullRequests prs={env.prs} />
    </section>
  );
}

function PermissionsSection({ projectId }: { projectId: number | null }) {
  // A room without a project has no saved rules to read.
  const [rules, setRules] = useState<PermissionRule[] | null>(projectId === null ? [] : null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [revokeError, setRevokeError] = useState<string | null>(null);
  const [revoking, setRevoking] = useState<ReadonlySet<number>>(new Set());
  const revokingRef = useRef(new Set<number>());
  // Only the newest read may answer; unmounting outdates all of them.
  const latestRead = useRef(0);

  const loadRules = useCallback(async () => {
    if (projectId === null) return;
    const read = ++latestRead.current;
    try {
      const saved = await hub.permissionRules(projectId);
      if (read !== latestRead.current) return;
      setRules(saved.filter((rule) => rule.scope === "always"));
      setLoadError(null);
    } catch (e) {
      if (read === latestRead.current) setLoadError(String(e));
    }
  }, [projectId]);

  useEffect(() => {
    // eslint-disable-next-line react-hooks/set-state-in-effect -- state is set only after the Hub answers.
    void loadRules();
    return () => { latestRead.current += 1; };
  }, [loadRules]);

  async function revoke(id: number) {
    if (revokingRef.current.has(id)) return;
    revokingRef.current.add(id);
    setRevoking(new Set(revokingRef.current));
    setRevokeError(null);
    try {
      await hub.revokePermissionRule(id);
      await loadRules();
    } catch (e) {
      setRevokeError(String(e));
    } finally {
      revokingRef.current.delete(id);
      setRevoking(new Set(revokingRef.current));
    }
  }

  return (
    <section className="side-section">
      <div className="side-section-head">
        <h3>Permissions</h3>
        {rules?.length === 0 && !loadError && <span className="side-row-end">No saved rules</span>}
      </div>
      {loadError && <p className="small err" role="alert">Could not load saved rules: {loadError}</p>}
      {revokeError && <p className="small err" role="alert">Could not revoke the rule: {revokeError}</p>}
      {rules === null && !loadError && <div className="side-skeleton" style={{ width: "50%" }} />}
      {rules?.map((rule) => (
        <div key={rule.id} className="side-row">
          <span className="side-row-main">
            <span className="mono">{rule.rule}</span>
            <span className="side-row-sub">
              {rule.provider === "antigravity"
                ? "All Antigravity sessions on this computer"
                : "All Claude agents in this project"}
            </span>
          </span>
          <button type="button" className="btn-sm" aria-label={`Revoke ${rule.rule}`} disabled={revoking.has(rule.id)}
            onClick={() => void revoke(rule.id)}>Revoke</button>
        </div>
      ))}
    </section>
  );
}

const SKELETON_SECTIONS = [
  { title: "Environment", widths: ["70%", "85%", "55%"] },
  { title: "Changes", widths: ["90%", "45%", "80%", "40%"] },
  { title: "Agents", widths: [] },
  { title: "Permissions", widths: [] },
];

function LoadingSections() {
  return SKELETON_SECTIONS.map(({ title, widths }) => (
    <section key={title} className="side-section">
      <div className="side-section-head"><h3>{title}</h3></div>
      {widths.map((width) => <div key={width} className="side-skeleton" style={{ width }} />)}
    </section>
  ));
}

export default function RoomInfoPanel(props: {
  code: string;
  env: Env | null;
  error: string | null;
  projectId: number | null;
  onReload: () => Promise<void>;
  onClose: () => void;
  onMembers: () => void;
}) {
  const { code, env, error, projectId } = props;

  function closeOnEscape(event: KeyboardEvent) {
    if (event.key === "Escape" && !event.defaultPrevented) props.onClose();
  }

  return (
    <aside className="side-panel" aria-label="Room info" aria-busy={!env && !error ? true : undefined} onKeyDown={closeOnEscape}>
      <div className="side-panel-bar">
        <h2>Room info</h2>
        <button type="button" className="btn icon-btn-sm" aria-label="Close room info" title="Close room info (Esc)"
          onClick={props.onClose}>{Icon.x(16)}</button>
      </div>
      <div className="side-panel-body" tabIndex={0} role="region" aria-label="Room details">
        {error && (
          <p className="side-alert small" role="alert">
            {env ? "Could not refresh room info" : "Could not load room info"}: {error}
          </p>
        )}
        {!env && !error && <LoadingSections />}
        {env && (
          <>
            <EnvironmentSection env={env} />
            <ChangesSection key={code} code={code} env={env} onReload={props.onReload} />
            <section className="side-section">
              <div className="side-section-head">
                <h3>Agents</h3>
                <button type="button" className="btn side-head-action" title="Open the providers menu" onClick={props.onMembers}>
                  {env.agents_connected} connected{Icon.chevronRight(12)}
                </button>
              </div>
            </section>
            <PermissionsSection key={projectId} projectId={projectId} />
          </>
        )}
      </div>
    </aside>
  );
}
