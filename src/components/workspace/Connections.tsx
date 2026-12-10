import { Fragment, useEffect, useReducer, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import { hub, type CliInfo, type LoginEvent, type Provider, type SetupInfo } from "../../lib/api";
import { Icon } from "../../lib/icons";
import { INITIAL_LOGIN, PROVIDER_UI, isRunning, loginReducer, statusText } from "./providerLogin";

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

/** Chép văn bản vào clipboard; trả Promise để nơi gọi xử lý lỗi. */
function copyText(text: string): Promise<void> {
  return navigator.clipboard.writeText(text);
}

function CopyButton({ text, onError }: { text: string; onError?: (message: string) => void }) {
  const [copied, setCopied] = useState(false);
  return (
    <button
      className="btn"
      onClick={() => {
        copyText(text)
          .then(() => { setCopied(true); setTimeout(() => setCopied(false), 1500); })
          .catch((e) => onError?.(`Could not copy: ${String(e)}`));
      }}
    >
      {copied ? "Copied" : "Copy"}
    </button>
  );
}

export default function Connections() {
  const [info, setInfo] = useState<SetupInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [clis, setClis] = useState<CliInfo[] | null>(null);
  const [checkingClis, setCheckingClis] = useState(true);
  const [clisError, setClisError] = useState<string | null>(null);
  const [activeProvider, setActiveProvider] = useState<Provider | null>(null);
  const [login, dispatch] = useReducer(loginReducer, INITIAL_LOGIN);
  // Provider vừa đăng nhập xong và đang chờ lần kiểm tra ngay sau đó (chỉ để hiện "Signed in" lạc quan).
  const [postLoginCheck, setPostLoginCheck] = useState<Provider | null>(null);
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

  const checkClis = (refresh: boolean) => {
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

  /** Probe lại đúng một provider sau đăng nhập rồi thay phần tử của nó trong danh sách. */
  const refreshOne = (provider: Provider) => {
    const seq = ++cliCheckSeqRef.current;
    setCheckingClis(false);
    hub.refreshProvider(provider)
      .then((c) => {
        if (cliCheckSeqRef.current !== seq) return;
        setClis((prev) => (prev ? prev.map((x) => (x.provider === provider ? c : x)) : prev));
        setClisError(null);
      })
      .catch((e) => {
        if (cliCheckSeqRef.current !== seq) return;
        setClisError(String(e));
      })
      .finally(() => setPostLoginCheck((p) => (p === provider ? null : p)));
  };

  const launchBrowser = (url: string) => {
    void openUrl(url).catch((e) => {
      dispatch({ type: "notice", message: `Could not open browser: ${String(e)}` });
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
        dispatch({ type: "output", text: ev.text });
      } else if (ev.kind === "url") {
        dispatch({ type: "url", url: ev.url });
        launchBrowser(ev.url);
      } else if (ev.kind === "needs_code") {
        dispatch({ type: "needs_code", optional: ev.optional });
      } else if (ev.kind === "needs_input") {
        setShowTerminal(true);
        dispatch({ type: "needs_input" });
      } else if (ev.kind === "done") {
        activeSessionRef.current = null;
        dispatch({
          type: "done",
          success: ev.success,
          message: ev.success ? "Signed in successfully." : (ev.message ?? "Sign-in failed."),
        });
        if (ev.success) setPostLoginCheck(ev.provider);
        refreshOne(ev.provider);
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
    dispatch({ type: "start" });
    // Id duy nhất, tăng dần, < 2^53; chặn trùng khi bấm nhiều lần trong cùng 1 ms.
    const session = Math.max(Date.now(), lastSessionRef.current + 1);
    lastSessionRef.current = session;
    activeSessionRef.current = session;
    hub.startLogin(provider, session).catch((e) => {
      if (activeSessionRef.current !== session) return;
      activeSessionRef.current = null;
      dispatch({ type: "done", success: false, message: String(e) });
    });
  };

  const cancelSignIn = (provider: Provider) => {
    // Cập nhật UI ngay và bỏ qua Done muộn của phiên cũ.
    activeSessionRef.current = null;
    setCodeInput("");
    dispatch({ type: "cancel" });
    void hub.cancelLogin(provider)
      .catch(() => {})
      .then(() => {
        if (activeSessionRef.current === null) checkClis(false);
      });
  };

  const submitCode = (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = codeInput.trim();
    if (!activeProvider || !trimmed || login.phase.kind !== "code") return;
    dispatch({ type: "submit" });
    hub.sendLoginInput(activeProvider, trimmed + "\r")
      .then(() => setCodeInput(""))
      .catch((err) => dispatch({ type: "submit_failed", message: String(err) }));
  };

  const sendInput = (text: string) => {
    if (!activeProvider) return;
    void hub.sendLoginInput(activeProvider, text).catch((e) => {
      dispatch({ type: "notice", message: String(e) });
    });
  };

  const submitInput = (e: React.FormEvent) => {
    e.preventDefault();
    sendInput(termInput + "\r");
    setTermInput("");
  };

  const dismissLogin = () => {
    dispatch({ type: "dismiss" });
    setActiveProvider(null);
    setShowTerminal(false);
  };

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

  const phase = login.phase;
  const running = isRunning(phase);
  const showCodeInput = phase.kind === "code" || phase.kind === "submitting";
  const codeOptional = showCodeInput && phase.optional;

  const renderPanel = (provider: Provider) => (
    <li key={`${provider}-login`} className="snippet" style={{ display: "flex", flexDirection: "column", gap: 8, listStyle: "none" }}>
      <div className="row" style={{ justifyContent: "space-between", flexWrap: "wrap" }}>
        <span className="small" role="status">
          <b>{PROVIDER_UI[provider].name}:</b>{" "}
          {phase.kind === "success"
            ? <span style={{ color: "var(--accent)" }}>{statusText(provider, login)}</span>
            : phase.kind === "error"
              ? <span className="err">{statusText(provider, login)}</span>
              : statusText(provider, login)}
          {login.notice && <span className="err"> ({login.notice})</span>}
        </span>
        <div className="row">
          {login.url && (
            <>
              <button className="btn" onClick={() => launchBrowser(login.url!)}>Open browser</button>
              <CopyButton text={login.url} onError={(message) => dispatch({ type: "notice", message })} />
            </>
          )}
          <button className="btn" onClick={() => setShowTerminal((v) => !v)}>
            {showTerminal ? "Hide details" : "Show details"}
          </button>
          {!running && <button className="btn" onClick={dismissLogin}>Dismiss</button>}
        </div>
      </div>

      {showCodeInput && (
        <form className="row" onSubmit={submitCode}>
          <input
            className="grow field"
            type="text"
            autoFocus={!codeOptional}
            autoComplete="off"
            spellCheck={false}
            value={codeInput}
            disabled={phase.kind === "submitting"}
            onChange={(e) => setCodeInput(e.target.value)}
            placeholder="Paste authorization code or callback URL…"
          />
          <button type="submit" className="pri" disabled={!codeInput.trim() || phase.kind === "submitting"}>
            {phase.kind === "submitting" ? "Connecting…" : "Submit"}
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
          {running && (
            <form className="row" onSubmit={submitInput}>
              <input
                className="grow field"
                type="text"
                autoComplete="off"
                spellCheck={false}
                value={termInput}
                onChange={(e) => setTermInput(e.target.value)}
                placeholder="Type confirmation or code and press Send…"
              />
              <button type="button" className="btn" onClick={() => sendInput("\r")}>Enter</button>
              <button type="submit" className="pri">Send</button>
            </form>
          )}
        </>
      )}
    </li>
  );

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
            const ui = PROVIDER_UI[c.provider];
            const isThis = activeProvider === c.provider;
            const rowRunning = isThis && running;
            // Chỉ hiện "Signed in" lạc quan trong lúc chờ lần kiểm tra ngay sau đăng nhập; sau đó theo logged_in thật.
            const auth = postLoginCheck === c.provider ? "signed-in" : authState(c);
            const actionLabel = auth === "signed-in" || auth === "expired" ? "Reconnect" : "Sign in";
            const label = rowRunning
              ? (actionLabel === "Reconnect" ? "Reconnecting…" : "Signing in…")
              : c.path ? authLabel(c, auth) : "CLI not found";
            const statusColor = rowRunning ? "var(--muted)" : !c.path || auth === "signed-out" || auth === "expired"
              ? "var(--err)"
              : auth === "signed-in" ? "var(--accent)" : "var(--muted)";
            const metadata = [c.version, c.path].filter(Boolean).join(" · ");
            const unknown = !rowRunning && c.path && auth === null;
            return (
              <Fragment key={c.provider}>
                <li className="row">
                  <div className="grow" style={{ display: "grid", gap: 4 }}>
                    <b>{ui.name}</b>
                    <span
                      className="row small"
                      style={{ color: statusColor }}
                      title={unknown ? "Strix couldn't read the sign-in status from this CLI." : undefined}
                    >
                      <span aria-hidden="true" style={{ flex: "0 0 8px", height: 8, borderRadius: "50%", background: "currentColor" }} />
                      {label}
                    </span>
                    {c.path ? (
                      <span className="small muted" style={{ overflowWrap: "anywhere" }}>{metadata}</span>
                    ) : (
                      <span className="small muted row" style={{ overflowWrap: "anywhere", flexWrap: "wrap" }}>
                        <span>{ui.installHint}</span>
                        {ui.installCommand && (
                          <>
                            <code>{ui.installCommand}</code>
                            <CopyButton text={ui.installCommand} onError={(message) => setClisError(message)} />
                          </>
                        )}
                      </span>
                    )}
                  </div>
                  {c.path && (
                    rowRunning ? (
                      <button className="btn" onClick={() => cancelSignIn(c.provider)}>Cancel</button>
                    ) : (
                      <button
                        className="btn"
                        aria-label={actionLabel === "Reconnect" ? `Reconnect ${ui.name}` : `Sign in to ${ui.name}`}
                        onClick={() => startSignIn(c.provider)}
                        disabled={running}
                      >
                        {actionLabel}
                      </button>
                    )
                  )}
                </li>
                {isThis && phase.kind !== "idle" && renderPanel(c.provider)}
              </Fragment>
            );
          })}
          {clis === null && checkingClis && <li className="small muted">Checking…</li>}
        </ul>
        {clisError && <p role="alert" className="small err" style={{ marginTop: 8 }}>Could not check CLI status: {clisError}</p>}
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
