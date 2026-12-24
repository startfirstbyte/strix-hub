import type { FormEvent, RefObject } from "react";
import type { Provider } from "../../../lib/api";
import { isRunning, PROVIDER_UI, statusText, type LoginState } from "../providerLogin";
import CopyButton from "./CopyButton";

function statusTone(phaseKind: LoginState["phase"]["kind"]): string | undefined {
  if (phaseKind === "success") return "var(--accent)";
  if (phaseKind === "error") return "var(--err)";
  return undefined;
}

export default function LoginPanel({
  provider,
  login,
  showTerminal,
  codeInput,
  termInput,
  logRef,
  onToggleTerminal,
  onLaunchBrowser,
  onDismiss,
  onNotice,
  onCodeChange,
  onSubmitCode,
  onTermChange,
  onSendInput,
  onSubmitInput,
}: {
  provider: Provider;
  login: LoginState;
  showTerminal: boolean;
  codeInput: string;
  termInput: string;
  logRef: RefObject<HTMLPreElement | null>;
  onToggleTerminal: () => void;
  onLaunchBrowser: (url: string) => void;
  onDismiss: () => void;
  onNotice: (message: string) => void;
  onCodeChange: (value: string) => void;
  onSubmitCode: (e: FormEvent) => void;
  onTermChange: (value: string) => void;
  onSendInput: (text: string) => void;
  onSubmitInput: (e: FormEvent) => void;
}) {
  const phase = login.phase;
  const running = isRunning(phase);
  const showCodeInput = phase.kind === "code" || phase.kind === "submitting";
  const codeOptional = showCodeInput && phase.optional;
  const tone = statusTone(phase.kind);

  return (
    <li className="snippet" style={{ display: "flex", flexDirection: "column", gap: 8, listStyle: "none" }}>
      <div className="row" style={{ justifyContent: "space-between", flexWrap: "wrap" }}>
        <span className="small" role="status">
          <b>{PROVIDER_UI[provider].name}:</b>{" "}
          {tone ? <span style={{ color: tone }}>{statusText(provider, login)}</span> : statusText(provider, login)}
          {login.notice && <span className="err"> ({login.notice})</span>}
        </span>
        <div className="row">
          {login.url && (
            <>
              <button className="btn" onClick={() => onLaunchBrowser(login.url!)}>
                Open browser
              </button>
              <CopyButton text={login.url} onError={onNotice} />
            </>
          )}
          <button className="btn" onClick={onToggleTerminal}>
            {showTerminal ? "Hide details" : "Show details"}
          </button>
          {!running && (
            <button className="btn" onClick={onDismiss}>
              Dismiss
            </button>
          )}
        </div>
      </div>

      {showCodeInput && (
        <form className="row" onSubmit={onSubmitCode}>
          <input
            className="grow field"
            type="text"
            autoFocus={!codeOptional}
            autoComplete="off"
            spellCheck={false}
            value={codeInput}
            disabled={phase.kind === "submitting"}
            onChange={(e) => onCodeChange(e.target.value)}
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
              background: "var(--surface)",
              borderRadius: 6,
              fontSize: 12,
              whiteSpace: "pre-wrap",
              wordBreak: "break-word",
            }}
          >
            {login.logs || "Waiting for CLI output…"}
          </pre>
          {running && (
            <form className="row" onSubmit={onSubmitInput}>
              <input
                className="grow field"
                type="text"
                autoComplete="off"
                spellCheck={false}
                value={termInput}
                onChange={(e) => onTermChange(e.target.value)}
                placeholder="Type confirmation or code and press Send…"
              />
              <button type="button" className="btn" onClick={() => onSendInput("\r")}>
                Enter
              </button>
              <button type="submit" className="pri">
                Send
              </button>
            </form>
          )}
        </>
      )}
    </li>
  );
}
