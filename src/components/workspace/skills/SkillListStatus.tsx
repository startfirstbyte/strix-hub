import type { useSkillList } from "./useSkillReads";

/** The line under the search box while the list has no rows to show, if it needs one. */
export default function SkillListStatus({ list, archived, creating }: {
  list: ReturnType<typeof useSkillList>;
  archived: boolean;
  /** True while the draft row of a new skill is listed. */
  creating: boolean;
}) {
  if (list.loading) return <p className="muted small split-list-empty">Loading skills…</p>;
  if (list.failed) {
    return (
      <div className="split-list-empty" role="alert">
        <p className="small err">Could not load skills: {list.error}</p>
        <button type="button" className="btn-sm" onClick={list.retry}>
          Retry
        </button>
      </div>
    );
  }
  if (creating || list.visible.length > 0) return null;
  if (list.skills.length > 0) return <p className="muted small split-list-empty">No matching skills.</p>;
  return (
    <p className="muted small split-list-empty">
      {archived ? "No archived skills." : "No active skills yet."}
    </p>
  );
}
