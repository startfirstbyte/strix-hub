import type { CliInfo, Provider } from "../../../lib/api";
import { PROVIDER_UI } from "../providerLogin";
import CopyButton from "./CopyButton";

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

function resolveStatusColor(rowRunning: boolean, hasPath: boolean, auth: AuthState): string {
  if (rowRunning) return "var(--muted)";
  if (!hasPath || auth === "signed-out" || auth === "expired") return "var(--err)";
  if (auth === "signed-in") return "var(--accent)";
  return "var(--muted)";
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
  const label = rowRunning
    ? actionLabel === "Reconnect"
      ? "Reconnecting…"
      : "Signing in…"
    : cli.path
      ? authLabel(cli, auth)
      : "CLI not found";
  const statusColor = resolveStatusColor(rowRunning, Boolean(cli.path), auth);
  const metadata = [cli.version, cli.path].filter(Boolean).join(" · ");
  const unknown = !rowRunning && cli.path && auth === null;

  return (
    <li className="row">
      <div className="grow" style={{ display: "grid", gap: 4 }}>
        <b>{ui.name}</b>
        <span
          className="row small"
          style={{ color: statusColor }}
          title={unknown ? "Strix couldn't read the sign-in status from this CLI." : undefined}
        >
          <span
            aria-hidden="true"
            style={{ flex: "0 0 8px", height: 8, borderRadius: "50%", background: "currentColor" }}
          />
          {label}
        </span>
        {cli.path ? (
          <span className="small muted" style={{ overflowWrap: "anywhere" }}>
            {metadata}
          </span>
        ) : (
          <span className="small muted row" style={{ overflowWrap: "anywhere", flexWrap: "wrap" }}>
            <span>{ui.installHint}</span>
            {ui.installCommand && (
              <>
                <code>{ui.installCommand}</code>
                <CopyButton text={ui.installCommand} onError={onCopyError} />
              </>
            )}
          </span>
        )}
      </div>
      {cli.path &&
        (rowRunning ? (
          <button className="btn" onClick={onCancelSignIn}>
            Cancel
          </button>
        ) : (
          <button
            className="btn"
            aria-label={actionLabel === "Reconnect" ? `Reconnect ${ui.name}` : `Sign in to ${ui.name}`}
            onClick={() => onStartSignIn(cli.provider)}
            disabled={anyRunning || !eventsReady}
          >
            {actionLabel}
          </button>
        ))}
    </li>
  );
}
