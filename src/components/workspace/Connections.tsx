import { useEffect, useState } from "react";
import { hub, type CliInfo, type SetupInfo } from "../../lib/api";
import { Icon } from "../../lib/icons";

function Snippet({ text }: { text: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <div className="snippet">
      <pre style={{ paddingRight: 44 }}>{text}</pre>
      <button className="btn icon-btn" style={{ position: "absolute", top: 4, right: 4 }} aria-label="Copy"
        onClick={() => { void navigator.clipboard.writeText(text); setCopied(true); setTimeout(() => setCopied(false), 1500); }}>
        {copied ? Icon.check(18) : Icon.copy(18)}
      </button>
    </div>
  );
}

function ConnectClaude() {
  const [running, setRunning] = useState(false);
  const [done, setDone] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const connect = () => {
    setRunning(true);
    setDone(false);
    setError(null);
    hub.connectClaudeCode()
      .then(() => setDone(true))
      .catch((e) => setError(String(e)))
      .finally(() => setRunning(false));
  };
  return (
    <div style={{ marginTop: 12 }}>
      <button className="pri" onClick={connect} disabled={running}>
        {running ? "Adding…" : "Add to Claude Code"}
      </button>
      <p className="small muted" style={{ marginTop: 8 }}>Writes the strix server to your Claude Code user config, replacing an existing "strix" entry if there is one.</p>
      <div role="status" className="small">{done ? "Added. New Claude Code sessions can use strix." : ""}</div>
      {error && <p role="alert" className="small err">Could not add the server: {error}</p>}
    </div>
  );
}

export default function Connections() {
  const [info, setInfo] = useState<SetupInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [clis, setClis] = useState<CliInfo[] | null>(null);
  const [signingIn, setSigningIn] = useState<string | null>(null);
  const [signInError, setSignInError] = useState<string | null>(null);
  useEffect(() => {
    hub.setup().then(setInfo).catch((e) => setError(String(e)));
    hub.providers().then(setClis).catch(() => setClis([]));
  }, []);
  const signIn = (provider: CliInfo["provider"]) => {
    setSigningIn(provider);
    setSignInError(null);
    hub.openLogin(provider)
      .catch((e) => setSignInError(String(e)))
      .finally(() => setSigningIn(null));
  };
  return (
    <section className="page">
      <h1 style={{ fontSize: 24, fontWeight: 600 }}>Connections</h1>
      <p className="muted">Connect each agent app once. They reach Strix at <code>{info?.mcp_url ?? "…"}</code> with a local token.</p>
      {error && <p className="err">{error}</p>}
      <div>
        <h2 style={{ fontSize: 18, marginBottom: 8 }}>Agents Strix can start</h2>
        <p className="small muted">Add agent runs these command-line tools in the project folder, signed in with your own accounts. For Antigravity, Strix adds the strix server to Antigravity's MCP config and allows its tools in Antigravity CLI settings (a .strix-bak copy is kept).</p>
        <ul className="list">
          {(clis ?? []).map((c) => (
            <li key={c.provider} className="row">
              <span style={{ width: 8, height: 8, borderRadius: "50%", background: c.path ? "var(--accent)" : "var(--err)" }} />
              <span className="grow"><b>{c.provider === "claude" ? "Claude Code" : "Antigravity CLI"}</b>{" "}
                <span className="small muted">{c.path ? `${c.version ?? ""} ${c.path}` : c.provider === "claude" ? "Not found. Install Claude Code, then click Sign in." : "Not found. Install Antigravity CLI (irm https://antigravity.google/install.ps1 | iex), then click Sign in."}</span>
              </span>
              {c.path && (
                <button className="btn" onClick={() => signIn(c.provider)} disabled={signingIn === c.provider}>
                  {signingIn === c.provider ? "Opening…" : "Sign in"}
                </button>
              )}
            </li>
          ))}
          {clis === null && <li className="small muted">Checking…</li>}
        </ul>
        {signInError && <p role="alert" className="small err" style={{ marginTop: 8 }}>{signInError}</p>}
      </div>
      {info && (
        <>
          <div>
            <h2 style={{ fontSize: 18, marginBottom: 8 }}>Invite your own Claude Code sessions</h2>
            <p className="small muted">Only needed for sessions you open yourself. Use the button below, or run this once in a terminal.</p>
            <Snippet text={info.claude_command} />
            <ConnectClaude />
          </div>
          <div>
            <h2 style={{ fontSize: 18, marginBottom: 8 }}>Antigravity</h2>
            <p className="small muted">Run once in a terminal:</p>
            <Snippet text={info.antigravity_command} />
            <p className="small muted" style={{ marginTop: 12 }}>Or merge into <code>%USERPROFILE%\.gemini\config\mcp_config.json</code>, then restart Antigravity.</p>
            <Snippet text={info.antigravity_json} />
          </div>
          <p className="small muted">Data and token: <code>{info.data_dir}</code>. Do not share the token.</p>
        </>
      )}
    </section>
  );
}
