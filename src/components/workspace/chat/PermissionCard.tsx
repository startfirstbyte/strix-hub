import { useState } from "react";
import { MCP_TOOL, SKILL_EDIT_TOOL, SKILL_SCRIPT_ADD_TOOL, SKILL_SCRIPT_TOOL, type PermissionDecision, type PermissionRequest } from "../../../lib/api";

/** Cards of actions the Hub runs itself: their own title, and no rule to save. */
const HUB_TITLES: Record<string, string | undefined> = {
  [MCP_TOOL]: "Call MCP tool",
  [SKILL_SCRIPT_TOOL]: "Run skill script",
  [SKILL_SCRIPT_ADD_TOOL]: "Save skill script",
  [SKILL_EDIT_TOOL]: "Save skill changes",
};

/**
 * Convert the edited rule to Antigravity's `command(<name>)` form using the same logic as the
 * Hub (`to_agy_rule`, `agy_native`): keep `command(x)` and extract the command name from `Bash(<simple command>)`.
 * The hub still checks when approval; this is only to warn on the repaired cell joints.
 */
function agyRuleOf(rule: string): string | null {
  const meta = /[*()"',]/;
  const r = rule.trim();
  const native = /^command\((.*)\)$/.exec(r);
  if (native) {
    const name = native[1].trim();
    return name && !/\s/.test(name) && !meta.test(name) ? `command(${name})` : null;
  }
  const bash = /^Bash\((.*)\)$/.exec(r);
  if (!bash) return null;
  let inner = bash[1].trim();
  if (inner.endsWith(":*")) inner = inner.slice(0, -2).trim();
  // The combined commands (connect, redirect, replace commands, flash...) cannot be moved.
  if (!inner || /[;|&<>`\n\r]|\$\(/.test(inner)) return null;
  const first = inner.split(/\s+/)[0];
  return meta.test(first) ? null : `command(${first})`;
}

type EditableRule = { rule: string; agy_rule: string | null; orig: string; on: boolean };

/** Antigravity form of a rule: the Hub's `agy_rule` while unedited, converted here once edited. */
const agyOf = (r: EditableRule) => (r.rule === r.orig ? r.agy_rule ?? null : agyRuleOf(r.rule));

/** Why the request offers no rule to edit. */
function NoRuleExplanation({ p, denyOnly, noRule, onceNoRule }: {
  p: PermissionRequest;
  denyOnly: boolean | undefined;
  noRule: boolean;
  onceNoRule: boolean | undefined;
}) {
  return (
    <p className="small muted" style={{ margin: 0 }}>
      {explanation()}
    </p>
  );

  function explanation() {
    if (p.provider_approval && p.dangerous) {
      return "Strix blocks approval of risky provider actions. Deny this request and ask for a safer approach.";
    }
    if (p.tool_name === SKILL_SCRIPT_TOOL) {
      return p.script_trust
        ? "Read the whole script above before you allow it. Always allow lets every agent in this project run this exact script without asking, until it changes or you revoke it in Skills. It doesn't cover project files or commands the script calls."
        : "Read the whole script above before you allow it. This approval covers one run.";
    }
    if (p.tool_name === SKILL_SCRIPT_ADD_TOOL) {
      return "Read the whole script above before you save it. Saving stores this exact text in the skill and doesn't run it. Strix asks again before an agent runs it.";
    }
    if (p.tool_name === SKILL_EDIT_TOOL) {
      return "Read the changes above before you allow them. Allowing saves exactly these changes as a new revision of the skill. Its documents and scripts stay as they are.";
    }
    if (p.tool_name === MCP_TOOL) {
      return "The first line names the server and tool; the rest is everything the call sends. Approval covers this one call.";
    }
    if (p.provider_approval) return "Approval applies to this action during the current turn.";
    if (onceNoRule) return "This command can't be saved as a rule (multi-line or comma), but you can allow this one run.";
    return (
      <>
        {noRule && !denyOnly && "This command can't be matched by a rule safely (multi-line or comma). "}
        Run it yourself in a terminal if you trust it.
      </>
    );
  }
}

/** The proposed rules, each one selectable and editable, with the notes that apply to them. */
function RuleEditor({ p, rules, agy, onPatch }: {
  p: PermissionRequest;
  rules: EditableRule[];
  agy: boolean;
  onPatch: (i: number, change: Partial<EditableRule>) => void;
}) {
  const many = rules.length > 1;
  return (
    <>
      <div className="small muted">
        {many ? "Rules (one per command; untick any you don't want to grant)" : "Rule"}
      </div>
      {rules.map((r, i) => (
        <div key={i} className="row" style={{ alignItems: "center", gap: 6 }}>
          {many && (
            <input
              type="checkbox"
              checked={r.on}
              aria-label={`Grant ${r.rule}`}
              onChange={(e) => onPatch(i, { on: e.target.checked })}
            />
          )}
          <input
            className="field mono"
            style={{ flex: 1 }}
            aria-label={many ? `Rule ${i + 1}` : "Rule"}
            value={r.rule}
            disabled={!r.on}
            onChange={(e) => onPatch(i, { rule: e.target.value })}
          />
          {agy && r.rule.trim() && !agyOf(r) && (
            <span className="small err" title="Antigravity can only store command(<name>) rules">Not supported by Antigravity</span>
          )}
        </div>
      ))}
      {agy && rules.some((r) => r.on && agyOf(r)) && (
        <div className="small muted">
          Will be saved as <span className="mono">{[...new Set(rules.filter((r) => r.on).map(agyOf).filter(Boolean))].join(", ")}</span> · applies to all Antigravity sessions on this computer
        </div>
      )}
      {p.already_allowed.length > 0 && (
        <div className="small err">
          Already allowed in this project before this request, yet the command was still blocked:{" "}
          <span className="mono">{p.already_allowed.join(", ")}</span>. Either it was approved while that turn was already running, or the rule is not taking effect (allowing it again won't help).
        </div>
      )}
      {p.once_only && (
        <div className="small muted">This command can only be allowed once. It can't be split safely, or the saved rule would also allow unsafe commands.</div>
      )}
    </>
  );
}

/** What a card can offer for its request: its title, and whether a rule can be edited or only a run allowed. */
function ruleOffer(p: PermissionRequest, agy: boolean) {
  // The Hub never saves a rule for its own cards; `script_trust` says whether a script run can be always allowed.
  const hubTitle = HUB_TITLES[p.tool_name];
  // Multi-line commands are inseparable: no rules match it (the rules do not contain down the line).
  const noRule = !!hubTitle || (!p.rules.length && !p.rule.trim());
  // The dangerous command with Antigravity was never entered into the configuration file: only Deny.
  const denyOnly = p.dangerous && (agy || p.provider_approval);
  // There are no rules, but Claude is waiting in line for the Hub to run this time.
  const onceNoRule = noRule && p.in_turn && (!agy || p.provider_approval) && !p.dangerous;
  return { hubTitle, noRule, denyOnly, onceNoRule };
}

function DecisionButtons({ p, offer: { noRule, denyOnly, onceNoRule }, busy, hasRules, onDecide }: {
  p: PermissionRequest;
  offer: ReturnType<typeof ruleOffer>;
  busy: boolean;
  /** A rule is ticked and not empty, so there is something to grant. */
  hasRules: boolean;
  onDecide: (decision: PermissionDecision) => void;
}) {
  const byRule = !denyOnly && !noRule;
  return (
    <div className="row" style={{ flexWrap: "wrap" }}>
      {onceNoRule && <button className="pri" disabled={busy} onClick={() => onDecide("once")}>{p.tool_name === SKILL_SCRIPT_ADD_TOOL ? "Save script" : "Allow once"}</button>}
      {byRule && <button className="pri" disabled={busy || !hasRules} onClick={() => onDecide("once")}>Allow once</button>}
      {byRule && !p.dangerous && !p.once_only && (
        <button className="btn" disabled={busy || !hasRules} onClick={() => onDecide("always")}>Always allow in this project</button>
      )}
      {p.tool_name === SKILL_SCRIPT_TOOL && p.script_trust && (
        <button className="btn" disabled={busy} onClick={() => onDecide("always")}>Always allow this script</button>
      )}
      <button className="btn" disabled={busy} onClick={() => onDecide("deny")}>Deny</button>
    </div>
  );
}

/**
 * License card: the merge command is divided into multiple rules, each one selecting and modifying cells;
 * The user chooses the rules they want to grant and then clicks Allow once / Always / Deny.
 */
export default function PermissionCard(props: {
  p: PermissionRequest;
  onDecide: (id: number, decision: PermissionDecision, rule?: string, note?: string) => Promise<void>;
}) {
  const { p } = props;
  const agy = p.provider === "antigravity";
  const [rules, setRules] = useState<EditableRule[]>(() => {
    const opts = p.rules.length ? p.rules : [{ rule: p.rule, agy_rule: p.agy_rule }];
    // Antigravity only saves the rule with the transition: when there are more rules, drop pre-selection.
    // rules that cannot be converted. The user can still edit them, for example to `command(<name>)`.
    return opts.map((o) => ({ ...o, orig: o.rule, on: !agy || opts.length === 1 || !!o.agy_rule }));
  });
  const offer = ruleOffer(p, agy);
  const { hubTitle, noRule, denyOnly, onceNoRule } = offer;
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const chosen = rules.filter((r) => r.on && r.rule.trim()).map((r) => r.rule.trim());

  function patch(i: number, change: Partial<EditableRule>) {
    setRules((rs) => rs.map((r, j) => (j === i ? { ...r, ...change } : r)));
  }

  async function go(decision: PermissionDecision) {
    setBusy(true);
    try {
      await props.onDecide(p.id, decision, decision === "deny" || hubTitle ? undefined : chosen.join("\n"), decision === "deny" ? note.trim() || undefined : undefined);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="strip" data-permission-id={p.id} tabIndex={-1} style={p.dangerous ? { border: "1px solid var(--err)" } : undefined} role="group" aria-label={`Permission request from ${p.from}`}>
      {hubTitle ? (
        <div><b>{hubTitle}</b> · requested by <b>{p.from}</b></div>
      ) : (
        <div><b>{p.from}</b> needs permission to run:</div>
      )}
      {p.dangerous && <div className="err small"><b>Risky command</b></div>}
      <pre className="perm-cmd mono">{p.command}</pre>
      {p.reason && <p className="perm-reason">{p.reason}</p>}
      {denyOnly || noRule ? (
        <NoRuleExplanation p={p} denyOnly={denyOnly} noRule={noRule} onceNoRule={onceNoRule} />
      ) : (
        <RuleEditor p={p} rules={rules} agy={agy} onPatch={patch} />
      )}
      <label className="sr" htmlFor={`perm-note-${p.id}`}>Reason for denying (optional)</label>
      <input id={`perm-note-${p.id}`} className="field" placeholder="Reason for denying (optional)" value={note} onChange={(e) => setNote(e.target.value)} />
      <DecisionButtons p={p} offer={offer} busy={busy} hasRules={chosen.length > 0} onDecide={(decision) => void go(decision)} />
    </div>
  );
}
