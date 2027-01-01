import type { CliInfo, Provider } from "../../../lib/api";
import { PROVIDER_UI } from "../providerLogin";
import CopyButton from "./CopyButton";
import type { StatusTone } from "./mcpServerModel";

type AuthState = "signed-in" | "expired" | "signed-out" | null;

function authState(c: CliInfo): AuthState {
  if (c.logged_in == null) return null;
  if (!c.logged_in) return "signed-out";
  const exp = c.login_expires_at ? Date.parse(c.login_expires_at) : NaN;
  return !Number.isNaN(exp) && exp <= Date.now() ? "expired" : "signed-in";
}

function authLabel(c: CliInfo, auth: AuthState): string {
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
}

function resolveStatusTone(rowRunning: boolean, hasPath: boolean, auth: AuthState): StatusTone {
  if (rowRunning) return "idle";
  if (!hasPath || auth === "signed-out" || auth === "expired") return "err";
  if (auth === "signed-in") return "ok";
  return "idle";
}

function statusLabel(cli: CliInfo, auth: AuthState, rowRunning: boolean, reconnecting: boolean): string {
  if (rowRunning) return reconnecting ? "Reconnecting…" : "Signing in…";
  return cli.path ? authLabel(cli, auth) : "CLI not found";
}

export default function ProviderRow({
  cli,
  rowRunning,
  anyRunning,
  eventsReady,
  optimisticSignedIn,
  onStartSignIn,
  onCancelSignIn,
  onCopyError,
}: {
  cli: CliInfo;
  rowRunning: boolean;
  anyRunning: boolean;
  eventsReady: boolean;
  optimisticSignedIn: boolean;
  onStartSignIn: (provider: Provider) => void;
  onCancelSignIn: () => void;
  onCopyError: (message: string) => void;
}) {
  const ui = PROVIDER_UI[cli.provider];
  const auth = optimisticSignedIn ? "signed-in" : authState(cli);
  const actionLabel = auth === "signed-in" || auth === "expired" ? "Reconnect" : "Sign in";
  const label = statusLabel(cli, auth, rowRunning, actionLabel === "Reconnect");
  const tone = resolveStatusTone(rowRunning, Boolean(cli.path), auth);
  const unknown = !rowRunning && cli.path && auth === null;
  const tooltip = [unknown ? "Strix couldn't read the sign-in status from this CLI." : null, cli.path]
    .filter(Boolean)
    .join("\n");

  return (
    <li className="agent">
      <div className="agent-line" title={tooltip || undefined}>
        <span className={`status-dot is-${tone}`} aria-hidden="true" />
        <b className="agent-name">{ui.name}</b>
        <span className={`small cut agent-state ${tone === "err" ? "err" : "muted"}`}>
          {[label, cli.version].filter(Boolean).join(" · ")}
        </span>
        {cli.path &&
          (rowRunning ? (
            <button className="btn-sm" onClick={onCancelSignIn}>
              Cancel
            </button>
          ) : (
            <button
              className="btn-sm"
              aria-label={actionLabel === "Reconnect" ? `Reconnect ${ui.name}` : `Sign in to ${ui.name}`}
              onClick={() => onStartSignIn(cli.provider)}
              disabled={anyRunning || !eventsReady}
            >
              {actionLabel}
            </button>
          ))}
      </div>
      {!cli.path && (
        <div className="row small muted agent-install">
          <span>{ui.installHint}</span>
          {ui.installCommand && (
            <>
              <code>{ui.installCommand}</code>
              <CopyButton text={ui.installCommand} onError={onCopyError} />
            </>
          )}
        </div>
      )}
    </li>
  );
}
