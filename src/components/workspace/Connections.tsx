import { Fragment, useId } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Icon } from "../../lib/icons";
import { defaultLoginTransport } from "../../lib/login";
import { fetchProviderCatalog, providerCatalogOptions, rememberProvider } from "../../stores/providerCatalog";
import { isRunning } from "./providerLogin";
import LoginPanel from "./connections/LoginPanel";
import McpServers from "./connections/McpServers";
import ProviderRow from "./connections/ProviderRow";
import { useProviderLogin } from "./connections/useProviderLogin";

export default function Connections() {
  const agentsTitleId = useId();
  const client = useQueryClient();
  const catalog = useQuery(providerCatalogOptions);
  const { data: clis = null, isFetching: checkingClis } = catalog;
  const {
    login,
    activeProvider,
    postLoginCheck,
    eventsReady,
    eventsError,
    showTerminal,
    setShowTerminal,
    codeInput,
    setCodeInput,
    termInput,
    setTermInput,
    logRef,
    cliActionError,
    setCliActionError,
    checkClis,
    launchBrowser,
    startSignIn,
    cancelSignIn,
    submitCode,
    sendInput,
    submitInput,
    dismissLogin,
    reportNotice,
  } = useProviderLogin({
    ...defaultLoginTransport,
    onProviderRefreshed: (cli) => rememberProvider(client, cli),
    onCheckClis: (refresh) => fetchProviderCatalog(client, refresh),
  });

  const clisError = cliActionError ?? (!checkingClis && catalog.error ? String(catalog.error) : null);
  const running = isRunning(login.phase);

  return (
    <section className="page">
      <h1 style={{ fontSize: 24, fontWeight: 600 }}>Connections</h1>
      <section className="conn-section" aria-labelledby={agentsTitleId}>
        <div className="conn-head">
          <h2 id={agentsTitleId}>Agents</h2>
          <div className="conn-head-actions">
            <button className="btn-sm" onClick={() => checkClis(true)} disabled={checkingClis}>
              {Icon.refresh(14)}
              {checkingClis ? "Checking…" : "Check again"}
            </button>
          </div>
        </div>
        <ul className="conn-box">
          {(clis ?? []).map((c) => {
            const isThis = activeProvider === c.provider;
            const rowRunning = isThis && running;
            return (
              <Fragment key={c.provider}>
                <ProviderRow
                  cli={c}
                  rowRunning={rowRunning}
                  anyRunning={running}
                  eventsReady={eventsReady}
                  optimisticSignedIn={postLoginCheck?.provider === c.provider}
                  onStartSignIn={startSignIn}
                  onCancelSignIn={cancelSignIn}
                  onCopyError={setCliActionError}
                />
                {isThis && login.phase.kind !== "idle" && (
                  <LoginPanel
                    provider={c.provider}
                    login={login}
                    showTerminal={showTerminal}
                    codeInput={codeInput}
                    termInput={termInput}
                    logRef={logRef}
                    onToggleTerminal={() => setShowTerminal((v) => !v)}
                    onLaunchBrowser={launchBrowser}
                    onDismiss={dismissLogin}
                    onNotice={reportNotice}
                    onCodeChange={setCodeInput}
                    onSubmitCode={submitCode}
                    onTermChange={setTermInput}
                    onSendInput={sendInput}
                    onSubmitInput={submitInput}
                  />
                )}
              </Fragment>
            );
          })}
          {clis === null && checkingClis && <li className="small muted agent">Checking…</li>}
        </ul>
        {clisError && (
          <p role="alert" className="small err">
            Could not check CLI status: {clisError}
          </p>
        )}
        {eventsError && (
          <p role="alert" className="small err">
            Could not listen for sign-in events: {eventsError}
          </p>
        )}
        <details className="small muted agents-help">
          <summary>How Strix runs these tools</summary>
          <p>
            Add agent runs these command-line tools in the project folder, signed in with your own accounts. Codex uses
            its CLI login and a sandbox: project writes require the Code label; Strix approval cards
            cannot expand its sandbox. For Antigravity, Strix adds the strix server to Antigravity's MCP config and
            allows its tools in Antigravity CLI settings (a .strix-bak copy is kept). MCP servers added below reach
            agents through the strix server, with your Allow, Ask or Block choice for each tool.
          </p>
        </details>
      </section>
      <McpServers />
    </section>
  );
}
