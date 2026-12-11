import { Fragment, useCallback, useEffect, useReducer, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import { hub, type CliInfo, type LoginEvent, type Provider } from "../../lib/api";
import { Icon } from "../../lib/icons";
import { INITIAL_LOGIN, PROVIDER_UI, isRunning, loginReducer, statusText } from "./providerLogin";

interface LoginAttempt {
  provider: Provider;
  session: number;
  prompt: { submitted: string | null } | null;
}

/** Complete the text to the clipboard; return Promise to the call center to handle the error. */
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
  const [clis, setClis] = useState<CliInfo[] | null>(null);
  const [checkingClis, setCheckingClis] = useState(true);
  const [clisError, setClisError] = useState<string | null>(null);
  const [activeProvider, setActiveProvider] = useState<Provider | null>(null);
  const [login, dispatch] = useReducer(loginReducer, INITIAL_LOGIN);
  // The provider has just logged in and is waiting for the check-in immediately afterwards (just to show "Signed in" is positive).
  const [postLoginCheck, setPostLoginCheck] = useState<LoginAttempt | null>(null);
  const [eventsReady, setEventsReady] = useState(false);
  const [eventsError, setEventsError] = useState<string | null>(null);
  const [showTerminal, setShowTerminal] = useState(false);
  const [codeInput, setCodeInput] = useState("");
  const [termInput, setTermInput] = useState("");
  const logRef = useRef<HTMLPreElement | null>(null);
  const activeAttempt = useRef<LoginAttempt | null>(null);
  const pendingCancel = useRef<Promise<void> | null>(null);
  const lastSessionRef = useRef(0);
  const cliCheckSeqRef = useRef(0);

  const checkClis = useCallback((refresh: boolean) => {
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
  }, []);

  /** Probe gets a provider after logging in and replaces its element in the list. */
  const refreshOne = useCallback((attempt: LoginAttempt) => {
    const { provider } = attempt;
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
      .finally(() => setPostLoginCheck((current) => current === attempt ? null : current));
  }, []);

  const launchBrowser = useCallback((url: string) => {
    const attempt = activeAttempt.current;
    const session = lastSessionRef.current;
    void openUrl(url).catch((e) => {
      if (activeAttempt.current !== attempt || lastSessionRef.current !== session) return;
      dispatch({ type: "notice", message: `Could not open browser: ${String(e)}` });
    });
  }, []);

  useEffect(() => {
    checkClis(false);
    return () => { cliCheckSeqRef.current += 1; };
  }, [checkClis]);

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    void listen<LoginEvent>("login-event", (event) => {
      const ev = event.payload;
      const attempt = activeAttempt.current;
      if (!active || !attempt || ev.session !== attempt.session || ev.provider !== attempt.provider) return;
      if (ev.kind === "output") {
        dispatch({ type: "output", text: ev.text });
      } else if (ev.kind === "url") {
        dispatch({ type: "url", url: ev.url });
        launchBrowser(ev.url);
      } else if (ev.kind === "needs_code") {
        const submitted = attempt.prompt?.submitted;
        if (submitted) setCodeInput((current) => current.trim() === submitted ? "" : current);
        attempt.prompt = { submitted: null };
        dispatch({ type: "needs_code", optional: ev.optional });
      } else if (ev.kind === "needs_input") {
        attempt.prompt = null;
        setShowTerminal(true);
        dispatch({ type: "needs_input" });
      } else if (ev.kind === "done") {
        activeAttempt.current = null;
        dispatch({
          type: "done",
          success: ev.success,
          message: ev.success ? "Signed in successfully." : (ev.message ?? "Sign-in failed."),
        });
        if (ev.success) setPostLoginCheck(attempt);
        refreshOne(attempt);
      }
    }).then((stop) => {
      if (!active) {
        stop();
        return;
      }
      unlisten = stop;
      setEventsReady(true);
    }).catch((error) => {
      if (active) setEventsError(String(error));
    });
    return () => {
      active = false;
      unlisten?.();
      const attempt = activeAttempt.current;
      activeAttempt.current = null;
      if (attempt) void hub.cancelLogin(attempt.provider).catch(() => {});
    };
  }, [launchBrowser, refreshOne]);

  useEffect(() => {
    if (showTerminal && logRef.current) {
      logRef.current.scrollTop = logRef.current.scrollHeight;
    }
  }, [login.logs, showTerminal]);

  const startSignIn = (provider: Provider) => {
    if (!eventsReady || activeAttempt.current) return;
    setActiveProvider(provider);
    setShowTerminal(false);
    setCodeInput("");
    setTermInput("");
    dispatch({ type: "start" });
    const session = Math.max(Date.now(), lastSessionRef.current + 1);
    lastSessionRef.current = session;
    const attempt: LoginAttempt = { provider, session, prompt: null };
    activeAttempt.current = attempt;
    void (async () => {
      // The Tauri cancel command targets a provider, so finish it before starting again.
      await pendingCancel.current;
      if (activeAttempt.current === attempt) await hub.startLogin(provider, session);
    })().catch((e) => {
      if (activeAttempt.current !== attempt) return;
      activeAttempt.current = null;
      dispatch({ type: "done", success: false, message: String(e) });
    });
  };

  const cancelSignIn = () => {
    const attempt = activeAttempt.current;
    if (!attempt) return;
    activeAttempt.current = null;
    setCodeInput("");
    dispatch({ type: "cancel" });
    const cancel = hub.cancelLogin(attempt.provider).catch(() => {});
    pendingCancel.current = cancel;
    void cancel.then(() => {
      if (pendingCancel.current === cancel) pendingCancel.current = null;
      if (lastSessionRef.current === attempt.session) checkClis(false);
    });
  };

  const submitCode = (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = codeInput.trim();
    const attempt = activeAttempt.current;
    const prompt = attempt?.prompt;
    if (!attempt || !prompt || prompt.submitted !== null || !trimmed || login.phase.kind !== "code") return;
    prompt.submitted = trimmed;
    const isCurrent = () => activeAttempt.current === attempt && attempt.prompt === prompt;
    dispatch({ type: "submit" });
    void hub.sendLoginInput(attempt.provider, trimmed + "\r")
      .then(() => {
        if (isCurrent()) setCodeInput("");
      })
      .catch((err) => {
        if (!isCurrent()) return;
        prompt.submitted = null;
        dispatch({ type: "submit_failed", message: String(err) });
      });
  };

  const sendInput = (text: string) => {
    const attempt = activeAttempt.current;
    if (!attempt) return;
    void hub.sendLoginInput(attempt.provider, text).catch((e) => {
      if (activeAttempt.current === attempt) dispatch({ type: "notice", message: String(e) });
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

  /** Login status returned by CLI, if Strix can read it. */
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
      <p className="muted">Sign in to each agent app Strix starts for you.</p>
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
            // Only show "Signed in" optimistic while waiting for the check-in immediately after logging in; then follow the real logged_in.
            const auth = postLoginCheck?.provider === c.provider ? "signed-in" : authState(c);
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
                      <button className="btn" onClick={cancelSignIn}>Cancel</button>
                    ) : (
                      <button
                        className="btn"
                        aria-label={actionLabel === "Reconnect" ? `Reconnect ${ui.name}` : `Sign in to ${ui.name}`}
                        onClick={() => startSignIn(c.provider)}
                        disabled={running || !eventsReady}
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
        {eventsError && <p role="alert" className="small err">Could not listen for sign-in events: {eventsError}</p>}
      </div>
    </section>
  );
}
