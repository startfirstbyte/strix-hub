import { useEffect, useState } from "react";
import { hub, type SetupInfo } from "../../lib/api";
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

export default function Connections() {
  const [info, setInfo] = useState<SetupInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => { hub.setup().then(setInfo).catch((e) => setError(String(e))); }, []);
  return (
    <section className="page">
      <h1 style={{ fontSize: 24, fontWeight: 600 }}>Connections</h1>
      <p className="muted">Connect each agent app once. They reach Strix at <code>{info?.mcp_url ?? "…"}</code> with a local token.</p>
      {error && <p className="err">{error}</p>}
      {info && (
        <>
          <div>
            <h2 style={{ fontSize: 18, marginBottom: 8 }}>Claude Code</h2>
            <p className="small muted">Run once in a terminal.</p>
            <Snippet text={info.claude_command} />
          </div>
          <div>
            <h2 style={{ fontSize: 18, marginBottom: 8 }}>Antigravity</h2>
            <p className="small muted">Add inside <code>"mcpServers"</code> in <code>%USERPROFILE%\.gemini\config\mcp_config.json</code>, then restart Antigravity.</p>
            <Snippet text={info.antigravity_json} />
          </div>
          <div>
            <h2 style={{ fontSize: 18, marginBottom: 8 }}>Secretary</h2>
            <p className="small muted">The secretary runs on Haiku through your Claude Code login. If Claude Code is installed and signed in, every new room has one; you can turn it off per room.</p>
          </div>
          <p className="small muted">Data and token: <code>{info.data_dir}</code>. Do not share the token.</p>
        </>
      )}
    </section>
  );
}
