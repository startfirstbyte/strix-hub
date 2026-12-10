import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import { hub, type CliInfo, type LoginEvent, type Provider, type SetupInfo } from "../../lib/api";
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

interface LoginState {
  status: "idle" | "running" | "success" | "error";
  url: string | null;
  logs: string;
  message: string | null;
  needsCode: boolean;
  needsInput: boolean;
  submittingCode: boolean;
}

const INITIAL_LOGIN: LoginState = {
  status: "idle",
  url: null,
  logs: "",
  message: null,
  needsCode: false,
  needsInput: false,
  submittingCode: false,
};

export default function Connections() {
  const [info, setInfo] = useState<SetupInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [clis, setClis] = useState<CliInfo[] | null>(null);
  const [checkingClis, setCheckingClis] = useState(true);
  const [clisError, setClisError] = useState<string | null>(null);
  const [activeProvider, setActiveProvider] = useState<Provider | null>(null);
  const [login, setLogin] = useState<LoginState>(INITIAL_LOGIN);
  const [showTerminal, setShowTerminal] = useState(false);
  const [codeInput, setCodeInput] = useState("");
  const [termInput, setTermInput] = useState("");
  const logRef = useRef<HTMLPreElement | null>(null);
  const activeRef = useRef<Provider | null>(null);
  activeRef.current = activeProvider;
  // Phiên đăng nhập đang chạy (id do UI sinh); sự kiện của phiên khác bị bỏ qua.
  const activeSessionRef = useRef<number | null>(null);
  const lastSessionRef = useRef(0);
  const cliCheckSeqRef = useRef(0);

  const checkClis = (refresh: boolean | "after-agy-login") => {
    const seq = ++cliCheckSeqRef.current;
    setCheckingClis(true);
    setClisError(null);
    hub.providers(refresh)
      .then((list) => {
        if (cliCheckSeqRef.current !== seq) return;
        setClis(list);
        setClisError(null);
      })
      .catch((e) => {
        if (cliCheckSeqRef.current !== seq) return;
        setClisError(String(e));
      })
      .finally(() => {
        if (cliCheckSeqRef.current === seq) setCheckingClis(false);
      });
  };

  useEffect(() => {
    hub.setup().then(setInfo).catch((e) => setError(String(e)));
    checkClis(false);
  }, []);

  useEffect(() => {
    const unlistenPromise = listen<LoginEvent>("login-event", (event) => {
      const ev = event.payload;
      if (ev.session !== activeSessionRef.current) return;
      if (ev.kind === "output") {
        setLogin((prev) => {
          const next = (prev.logs + ev.text).slice(-8000);
          return { ...prev, logs: next };
        });
      } else if (ev.kind === "url") {
        setLogin((prev) => ({ ...prev, url: ev.url }));
        launchBrowser(ev.url);
      } else if (ev.kind === "needs_code") {
        setLogin((prev) => ({ ...prev, needsCode: true, submittingCode: false }));
      } else if (ev.kind === "needs_input") {
        setShowTerminal(true);
        setLogin((prev) => ({ ...prev, needsInput: true, submittingCode: false }));
      } else if (ev.kind === "done") {
        activeSessionRef.current = null;
        setLogin((prev) => ({
          ...prev,
          status: ev.success ? "success" : "error",
          submittingCode: false,
          message: ev.success ? "Signed in successfully." : (ev.message ?? "Sign-in failed."),
        }));
        checkClis(ev.provider === "antigravity" ? "after-agy-login" : ev.success);
      }
    });
    return () => {
      void unlistenPromise.then((unlisten) => unlisten());
      if (activeSessionRef.current !== null && activeRef.current) {
        activeSessionRef.current = null;
        void hub.cancelLogin(activeRef.current);
      }
    };
  }, []);

  useEffect(() => {
    if (showTerminal && logRef.current) {
      logRef.current.scrollTop = logRef.current.scrollHeight;
    }
  }, [login.logs, showTerminal]);

  const startSignIn = (provider: Provider) => {
    setActiveProvider(provider);
    setShowTerminal(false);
    setCodeInput("");
    setTermInput("");
    setLogin({ ...INITIAL_LOGIN, status: "running" });
    // Id duy nhất, tăng dần, < 2^53; chặn trùng khi bấm nhiều lần trong cùng 1 ms.
    const session = Math.max(Date.now(), lastSessionRef.current + 1);
    lastSessionRef.current = session;
    activeSessionRef.current = session;
    hub.startLogin(provider, session).catch((e) => {
      if (activeSessionRef.current !== session) return;
      activeSessionRef.current = null;
      setLogin({ ...INITIAL_LOGIN, status: "error", message: String(e) });
    });
  };

  const cancelSignIn = (provider: Provider) => {
    // Cập nhật UI ngay và bỏ qua Done muộn của phiên cũ.
    activeSessionRef.current = null;
    setCodeInput("");
    setLogin((prev) => ({ ...prev, status: "error", submittingCode: false, message: "Sign-in cancelled." }));
    void hub.cancelLogin(provider)
      .catch(() => {})
      .then(() => {
        if (activeSessionRef.current === null) {
          checkClis(provider === "antigravity" ? "after-agy-login" : false);
        }
      });
  };

  const submitCode = (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = codeInput.trim();
    if (!activeProvider || !trimmed) return;
    setLogin((prev) => ({ ...prev, submittingCode: true, message: null }));
    setCodeInput("");
    void hub.sendLoginInput(activeProvider, trimmed + "\r").catch((err) => {
      setLogin((prev) => ({ ...prev, submittingCode: false, message: String(err) }));
    });
  };

  const sendInput = (text: string) => {
    if (!activeProvider) return;
    void hub.sendLoginInput(activeProvider, text).catch((e) => {
      setLogin((prev) => ({ ...prev, message: String(e) }));
    });
  };

  const submitInput = (e: React.FormEvent) => {
    e.preventDefault();
    sendInput(termInput + "\r");
    setTermInput("");
  };

  const launchBrowser = (url: string) => {
    void openUrl(url).catch((e) => {
      setLogin((prev) => ({ ...prev, message: `Could not open browser: ${String(e)}` }));
    });
  };

  const providerName = (p: Provider) => (p === "codex" ? "Codex CLI" : p === "claude" ? "Claude Code" : "Antigravity CLI");

  /** Trạng thái đăng nhập do CLI trả về, nếu Strix đọc được. */
  const authState = (c: CliInfo): "signed-in" | "expired" | "signed-out" | null => {
    if (c.logged_in == null) return null;
    if (!c.logged_in) return "signed-out";
    const exp = c.login_expires_at ? Date.parse(c.login_expires_at) : NaN;
    return !Number.isNaN(exp) && exp <= Date.now() ? "expired" : "signed-in";
  };
  const authLabel = (c: CliInfo, auth: ReturnType<typeof authState>) => {
    switch (auth) {
      case "signed-in": {
        const exp = c.login_expires_at ? new Date(c.login_expires_at) : null;
        return exp && !Number.isNaN(exp.getTime()) ? `Signed in · until ${exp.toLocaleDateString()}` : "Signed in";
      }
      case "expired":
        return "Session expired";
      case "signed-out":
        return "Not signed in";
      default:
        return "Sign-in status unknown";
    }
  };

  return (
    <section className="page">
      <h1 style={{ fontSize: 24, fontWeight: 600 }}>Connections</h1>
      <p className="muted">Connect each agent app once. They reach Strix at <code>{info?.mcp_url ?? "…"}</code> with a local token.</p>
      {error && <p className="err">{error}</p>}
      <div>
        <div className="row" style={{ justifyContent: "space-between", marginBottom: 8 }}>
          <h2 style={{ fontSize: 18 }}>Agents Strix can start</h2>
          <button
            className="btn"
            onClick={() => checkClis(true)}
            disabled={checkingClis}
          >
            {Icon.refresh(16)}
            {checkingClis ? "Checking…" : "Check again"}
          </button>
        </div>
        <p className="small muted">Add agent runs these command-line tools in the project folder, signed in with your own accounts. Codex uses its CLI login and a sandbox: project writes require the Code label or writer role; Strix approval cards cannot expand its sandbox. For Antigravity, Strix adds the strix server to Antigravity's MCP config and allows its tools in Antigravity CLI settings (a .strix-bak copy is kept).</p>
        <ul className="list">
          {(clis ?? []).map((c) => {
            const isThis = activeProvider === c.provider;
            const isRunning = isThis && login.status === "running";
            const isDone = isThis && login.status === "success";
            const auth = authState(c) ?? (isDone ? "signed-in" : null);
            const actionLabel = isDone || auth === "signed-in" || auth === "expired" ? "Reconnect" : "Sign in";
            const label = isRunning
              ? (actionLabel === "Reconnect" ? "Reconnecting…" : "Signing in…")
              : c.path ? authLabel(c, auth) : "CLI not found";
            const statusColor = isRunning ? "var(--muted)" : !c.path || auth === "signed-out" || auth === "expired"
              ? "var(--err)"
              : auth === "signed-in" ? "var(--accent)" : "var(--muted)";
            const metadata = [c.version, c.path].filter(Boolean).join(" · ");
            return (
              <li key={c.provider} className="row">
                <div className="grow" style={{ display: "grid", gap: 4 }}>
                  <b>{providerName(c.provider)}</b>
                  <span className="row small" style={{ color: statusColor }}>
                    <span aria-hidden="true" style={{ flex: "0 0 8px", height: 8, borderRadius: "50%", background: "currentColor" }} />
                    {label}
                  </span>
                  <span className="small muted" style={{ overflowWrap: "anywhere" }}>
                    {c.path ? metadata : c.provider === "codex" ? "Install Codex CLI (npm install -g @openai/codex)." : c.provider === "claude" ? "Install Claude Code." : "Install Antigravity CLI (irm https://antigravity.google/install.ps1 | iex)."}
                  </span>
                </div>
                {c.path && (
                  isRunning ? (
                    <button className="btn" onClick={() => cancelSignIn(c.provider)}>Cancel</button>
                  ) : (
                    <button
                      className="btn"
                      aria-label={actionLabel === "Reconnect" ? `Reconnect ${providerName(c.provider)}` : `Sign in to ${providerName(c.provider)}`}
                      onClick={() => startSignIn(c.provider)}
                      disabled={login.status === "running"}
                    >
                      {actionLabel}
                    </button>
                  )
                )}
              </li>
            );
          })}
          {clis === null && checkingClis && <li className="small muted">Checking…</li>}
        </ul>
        {clisError && <p role="alert" className="small err" style={{ marginTop: 8 }}>Could not check CLI status: {clisError}</p>}

        {activeProvider && login.status !== "idle" && (
          <div className="snippet" style={{ marginTop: 12, display: "flex", flexDirection: "column", gap: 8 }}>
            <div className="row" style={{ justifyContent: "space-between", flexWrap: "wrap" }}>
              <span className="small" role="status">
                <b>{providerName(activeProvider)}:</b>{" "}
                {login.status === "running" && (login.submittingCode
                  ? "Completing sign-in…"
                  : login.needsCode
                    ? (login.url
                      ? "Finish signing in through your browser, then paste the authorization code or callback URL below."
                      : "Paste the authorization code or callback URL below.")
                    : login.url
                      ? "Continue in your browser to finish signing in."
                      : login.needsInput
                        ? "Check the message from the CLI in the details."
                        : activeProvider === "codex"
                          ? "Waiting for Codex to provide a sign-in link…"
                          : "Starting sign-in session…")}
                {login.status === "running" && login.message && <span className="err"> ({login.message})</span>}
                {login.status === "success" && <span style={{ color: "var(--accent)" }}>{login.message}</span>}
                {login.status === "error" && <span className="err">{login.message}</span>}
              </span>
              <div className="row">
                {login.url && (
                  <button className="btn" onClick={() => launchBrowser(login.url!)}>
                    Open browser
                  </button>
                )}
                <button className="btn" onClick={() => setShowTerminal((v) => !v)}>
                  {showTerminal ? "Hide details" : "Show details"}
                </button>
              </div>
            </div>

            {login.status === "running" && login.needsCode && (
              <form className="row" onSubmit={submitCode}>
                <input
                  className="grow"
                  type="text"
                  autoFocus
                  value={codeInput}
                  disabled={login.submittingCode}
                  onChange={(e) => setCodeInput(e.target.value)}
                  placeholder="Paste authorization code or callback URL…"
                  style={{
                    padding: "6px 8px",
                    borderRadius: 6,
                    border: "1px solid var(--line)",
                    background: "var(--bg)",
                    color: "var(--ink)",
                    fontSize: 13,
                  }}
                />
                <button type="submit" className="pri" disabled={!codeInput.trim() || login.submittingCode}>
                  {login.submittingCode ? "Connecting…" : "Submit"}
                </button>
              </form>
            )}

            {showTerminal && (
              <>
                <pre
                  ref={logRef}
                  style={{
                    maxHeight: 200,
                    overflowY: "auto",
                    margin: 0,
                    padding: 8,
                    background: "var(--bg)",
                    borderRadius: 6,
                    fontSize: 12,
                    whiteSpace: "pre-wrap",
                    wordBreak: "break-word",
                  }}
                >
                  {login.logs || "Waiting for CLI output…"}
                </pre>
                {login.status === "running" && !login.needsCode && (activeProvider !== "codex" || login.logs.trim() !== "") && (
                  <form className="row" onSubmit={submitInput}>
                    <input
                      className="grow"
                      type="text"
                      value={termInput}
                      onChange={(e) => setTermInput(e.target.value)}
                      placeholder="Type confirmation or code and press Send…"
                      style={{
                        padding: "6px 8px",
                        borderRadius: 6,
                        border: "1px solid var(--line)",
                        background: "var(--bg)",
                        color: "var(--ink)",
                        fontSize: 13,
                      }}
                    />
                    <button type="button" className="btn" onClick={() => sendInput("\r")}>
                      Enter
                    </button>
                    <button type="submit" className="pri">
                      Send
                    </button>
                  </form>
                )}
              </>
            )}
          </div>
        )}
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
          <div>
            <h2 style={{ fontSize: 18, marginBottom: 8 }}>Invite your own Codex sessions</h2>
            <p className="small muted">Merge into <code>$CODEX_HOME/config.toml</code> (default: <code>~/.codex/config.toml</code>), then restart Codex. Agents started by Strix connect automatically.</p>
            <Snippet text={info.codex_toml} />
          </div>
        </>
      )}
    </section>
  );
}
