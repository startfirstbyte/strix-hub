import { useEffect, useRef, useState } from "react";
import type { CliInfo, Label, NewRoomProvider, Provider } from "../../../lib/api";
import { Icon, ProviderBadge } from "../../../lib/icons";
import { PROVIDERS } from "../../../lib/providers";
import { connected } from "./roomProviders";

const titleOf = (provider: Provider) => PROVIDERS.find((meta) => meta.id === provider)?.title ?? provider;

/** The chip text: the read state, else up to two agent names, else the first and how many more. */
function teamSummary(loadFailed: boolean, loading: boolean, names: string[]): string {
  if (loadFailed) return "Agents unavailable";
  if (loading) return "Loading agents…";
  if (names.length === 0) return "No agents";
  if (names.length <= 2) return names.join(", ");
  return `${names[0]} +${names.length - 1}`;
}

/** The line under an agent's name in the menu; `row` is its place in the team, if it has one. */
function memberSubtitle(row: NewRoomProvider | undefined, labelNames: string | undefined): string {
  if (!row) return "Not in this room";
  if (row.master) return "Master · plans and hands out the work";
  return labelNames || "No labels";
}

export default function AgentPicker({
  team,
  clis,
  labels,
  loadFailed,
  busy,
  invalid,
  describedBy,
  onChange,
  onOpenConnections,
}: {
  /** Null while the agents load. */
  team: NewRoomProvider[] | null;
  clis: Record<Provider, CliInfo | undefined> | undefined;
  labels: readonly Label[] | undefined;
  loadFailed: boolean;
  busy: boolean;
  invalid: boolean;
  describedBy?: string;
  onChange: (choice: { providers: Provider[]; master: Provider | null }) => void;
  onOpenConnections: () => void;
}) {
  const [menu, setMenu] = useState(false);
  const wrap = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const popover = useRef<HTMLDivElement>(null);
  const open = menu && team !== null && !busy;

  useEffect(() => {
    if (!open) return;
    popover.current?.querySelector<HTMLButtonElement>('[role="checkbox"]')?.focus();
    function onMouseDown(e: MouseEvent) {
      if (!wrap.current?.contains(e.target as Node)) setMenu(false);
    }
    document.addEventListener("mousedown", onMouseDown);
    return () => document.removeEventListener("mousedown", onMouseDown);
  }, [open]);

  const members = team?.map((row) => row.provider) ?? [];
  const master = team?.find((row) => row.master)?.provider ?? null;
  // The Master is named first.
  const names = [...members].sort((a, b) => Number(b === master) - Number(a === master)).map(titleOf);
  const summary = teamSummary(loadFailed, !team, names);

  const fullNames = names.map((name, i) => (i === 0 ? `${name} (Master)` : name)).join(", ");

  function toggle(provider: Provider) {
    const providers = members.includes(provider) ? members.filter((id) => id !== provider) : [...members, provider];
    onChange({ providers, master });
  }

  return (
    <div className="setup-item" ref={wrap}>
      {open && (
        <div
          ref={popover}
          className="prov-pop setup-menu align-right"
          role="dialog"
          aria-label="Agents in this room"
          onKeyDown={(e) => {
            if (e.key !== "Escape") return;
            e.preventDefault();
            setMenu(false);
            trigger.current?.focus();
          }}
        >
          <div className="permission-mode-title">Agents in this room</div>
          {PROVIDERS.map((meta) => {
            const cli = clis?.[meta.id];
            if (!connected(cli)) {
              const signedOut = Boolean(cli?.path) && cli?.logged_in === false;
              return (
                <div key={meta.id} className="setup-agent">
                  <div className="prov-line is-missing">
                    <span className="setup-check" />
                    <ProviderBadge name={meta.id} />
                    <span className="prov-line-text">
                      <span className="prov-line-name">{meta.title}</span>
                      <span className="prov-line-sub">{signedOut ? "Not signed in" : "Not installed"}</span>
                    </span>
                  </div>
                  <button type="button" className="btn-sm" onClick={onOpenConnections}>
                    {signedOut ? "Sign in" : "Set up"}
                  </button>
                </div>
              );
            }
            const row = team.find((item) => item.provider === meta.id);
            const labelNames = row?.label_ids
              .map((id) => labels?.find((label) => label.id === id)?.name)
              .filter(Boolean)
              .join(", ");
            return (
              <div key={meta.id} className="setup-agent">
                <button type="button" className="prov-line" role="checkbox" aria-checked={Boolean(row)} onClick={() => toggle(meta.id)}>
                  <span className="setup-check">{row ? Icon.check(12) : null}</span>
                  <ProviderBadge name={meta.id} />
                  <span className="prov-line-text">
                    <span className="prov-line-name">
                      {meta.title}
                      {row?.master && <span role="img" aria-label="Master">{Icon.star(12, true)}</span>}
                    </span>
                    <span className="prov-line-sub">{memberSubtitle(row, labelNames)}</span>
                  </span>
                </button>
                {row && !row.master && (
                  <button type="button" className="btn-sm" aria-label={`Make ${meta.title} the Master`}
                    onClick={() => onChange({ providers: members, master: meta.id })}>
                    Make Master
                  </button>
                )}
              </div>
            );
          })}
          <p className="setup-foot">Starts with the team of your last room. Change labels and models inside the room.</p>
        </div>
      )}
      <button
        ref={trigger}
        type="button"
        className="folder-chip setup-chip"
        aria-label={`Agents: ${fullNames || summary}`}
        title={fullNames || undefined}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-invalid={invalid || undefined}
        aria-describedby={describedBy}
        disabled={!team || loadFailed || busy}
        onClick={() => setMenu(!menu)}
      >
        {members.length > 0 && (
          <span className="prov-stack setup-stack">
            {members.map((id) => (
              <span key={id} className="prov-stack-item">
                <ProviderBadge name={id} />
              </span>
            ))}
          </span>
        )}
        <span className="cut">{summary}</span>
        {Icon.chevronDown(14)}
      </button>
    </div>
  );
}
