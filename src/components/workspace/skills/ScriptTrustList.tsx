import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { hub, type SkillScriptTrust } from "../../../lib/api";
import { useStickyError } from "../../../stores/hubQueries";
import { skillScriptTrustsOptions } from "../../../stores/libraryQueries";

const HEADING_ID = "script-trusts-heading";

function ScriptTrustRow({ skillId, trust }: { skillId: number; trust: SkillScriptTrust }) {
  const client = useQueryClient();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function revoke() {
    const { queryKey } = skillScriptTrustsOptions(skillId);
    setBusy(true);
    setError(null);
    try {
      await hub.revokeSkillScriptTrust(trust.id);
      client.setQueryData(queryKey, (trusts) => trusts?.filter((item) => item.id !== trust.id));
      void client.invalidateQueries({ queryKey, exact: true });
    } catch (reason) {
      // A failure carries no HTTP status, so read the list to tell whether the trust is already gone.
      await client.invalidateQueries({ queryKey, exact: true });
      if (client.getQueryData(queryKey)?.some((item) => item.id === trust.id)) {
        setError(String(reason));
        setBusy(false);
      }
    }
  }

  return (
    <li>
      <div className="doc-row is-trust">
        <span className="doc-name cut grow" title={trust.script_name}>{trust.script_name}</span>
        <span className="small muted cut grow" title={trust.project_name}>{trust.project_name}</span>
        <button
          type="button"
          className="btn-sm"
          disabled={busy}
          aria-label={`Revoke ${trust.script_name} in ${trust.project_name}`}
          onClick={() => void revoke()}
        >
          Revoke
        </button>
      </div>
      {error && (
        <div className="row" role="alert">
          <span className="small err">Could not revoke: {error}</span>
          <button type="button" className="btn-sm" onClick={() => setError(null)}>
            Dismiss
          </button>
        </div>
      )}
    </li>
  );
}

/** The scripts of a saved skill that projects always allow, each one revocable. */
export default function ScriptTrustList({ skillId, hasScripts }: { skillId: number; hasScripts: boolean }) {
  const options = skillScriptTrustsOptions(skillId);
  const query = useQuery(options);
  const error = useStickyError(options.queryKey, query.error, query.data !== undefined);
  const trusts = query.data ?? [];
  // Only a skill with scripts can have trusts, so other skills do not flash a loading line.
  const loading = hasScripts && query.isPending && !error;
  if (!loading && !error && trusts.length === 0) return null;

  return (
    <section className="doc-section" aria-labelledby={HEADING_ID}>
      <h3 id={HEADING_ID} className="label">Always allowed</h3>
      <span className="field-help">These scripts run without asking in the listed project, except in rooms that use legacy settings.</span>
      {loading && <span className="muted xs" role="status">Loading always allowed scripts…</span>}
      {error && (
        <div className="row" role="alert">
          <span className="small err">Could not load always allowed scripts: {error}</span>
          <button type="button" className="btn-sm" onClick={() => void query.refetch()}>
            Retry
          </button>
        </div>
      )}
      {trusts.length > 0 && (
        <ul className="doc-list" aria-label="Always allowed scripts">
          {trusts.map((trust) => (
            <ScriptTrustRow key={trust.id} skillId={skillId} trust={trust} />
          ))}
        </ul>
      )}
    </section>
  );
}
