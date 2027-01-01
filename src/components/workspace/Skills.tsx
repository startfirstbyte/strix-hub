import { useEffect, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { foldText, hub, type SkillDetail, type SkillSummary } from "../../lib/api";
import { Icon } from "../../lib/icons";
import { useStickyError } from "../../stores/hubQueries";
import { skillListOptions, skillOptions, skillScriptTrustsOptions } from "../../stores/libraryQueries";
import SkillEditor from "./skills/SkillEditor";
import { formatSkillDate } from "./skills/format";
import SkillSwitch, { needsDescription, NEEDS_DESCRIPTION_HINT } from "./skills/SkillSwitch";

type Selection = { kind: "new" } | { kind: "skill"; id: number } | null;

/** The skill the detail pane shows: the picked one while the list has it, else the first visible one. */
function shownSkillId(selection: Selection, skills: SkillSummary[], visible: SkillSummary[]): number | null {
  if (selection?.kind === "new") return null;
  if (selection?.kind === "skill" && skills.some((item) => item.id === selection.id)) return selection.id;
  return visible[0]?.id ?? null;
}

/** Skills library screen: browse active or archived skills and edit Markdown instructions. */
export default function Skills() {
  const client = useQueryClient();
  const [archived, setArchived] = useState(false);
  const [search, setSearch] = useState("");
  const [selection, setSelection] = useState<Selection>(null);
  const [toast, setToast] = useState<string | null>(null);
  const [togglingId, setTogglingId] = useState<number | null>(null);
  const [toggleError, setToggleError] = useState<string | null>(null);
  const togglingRef = useRef(false);

  useEffect(() => {
    if (!toast) return;
    const timer = window.setTimeout(() => setToast(null), 1500);
    return () => window.clearTimeout(timer);
  }, [toast]);

  const listQueryOpts = skillListOptions(archived);
  const listQuery = useQuery(listQueryOpts);
  const listError = useStickyError(listQueryOpts.queryKey, listQuery.error, listQuery.data !== undefined);
  const skills = listQuery.data ?? [];
  const query = foldText(search.trim());
  const filteredSkills = query
    ? skills.filter((item) => foldText(item.name).includes(query))
    : skills;

  const creating = selection?.kind === "new";
  const selectedId = shownSkillId(selection, skills, filteredSkills);
  const selectedSkill = skills.find((item) => item.id === selectedId);

  const detailOpts = skillOptions(selectedId ?? 0);
  const detailQuery = useQuery({ ...detailOpts, enabled: selectedId !== null });
  const detailError = useStickyError(
    detailOpts.queryKey,
    selectedId !== null ? detailQuery.error : null,
    selectedId === null || detailQuery.data !== undefined,
  );

  function switchFilter(nextArchived: boolean) {
    setArchived(nextArchived);
    setSelection(null);
  }

  function startNewSkill() {
    setArchived(false);
    setSelection({ kind: "new" });
  }

  function updateSkillCaches(saved: SkillDetail) {
    const summary: SkillSummary = {
      id: saved.id,
      name: saved.name,
      description: saved.description,
      enabled: saved.enabled,
      revision: saved.revision,
      revision_id: saved.revision_id,
      archived: saved.archived,
      updated_at: saved.updated_at,
      proposed_by: saved.proposed_by,
      document_count: saved.document_count ?? saved.documents?.length ?? 0,
      script_count: saved.script_count ?? saved.scripts?.length ?? 0,
    };
    client.setQueryData(skillOptions(saved.id).queryKey, saved);
    client.setQueryData(skillListOptions(saved.archived).queryKey, (existing = []) => [
      summary,
      ...existing.filter((item) => item.id !== saved.id),
    ]);
    void client.invalidateQueries({ queryKey: ["skills"] });
    // A new revision can change or drop a script, which ends its trust.
    void client.invalidateQueries({ queryKey: skillScriptTrustsOptions(saved.id).queryKey });
  }

  /**
   * Archive and restore change no content, so only the state is copied. A summary's revision on top
   * of cached scripts would let a Save drop a newer script instead of reporting a conflict.
   */
  function updateCachedDetailState({ id, archived, enabled, updated_at }: SkillSummary) {
    client.setQueryData(skillOptions(id).queryKey, (prev) =>
      prev ? { ...prev, archived, enabled, updated_at } : prev,
    );
  }

  function handleEditStart(id: number) {
    setSelection((prev) => (prev?.kind === "skill" && prev.id === id ? prev : { kind: "skill", id }));
  }

  function handleSaved(saved: SkillDetail, wasNew: boolean) {
    updateSkillCaches(saved);
    if (wasNew) setSelection({ kind: "skill", id: saved.id });
    setToast(`Saved - revision ${saved.revision}`);
  }

  function handleLoadLatest(latest: SkillDetail) {
    updateSkillCaches(latest);
  }

  function handleArchived(summary: SkillSummary) {
    updateCachedDetailState(summary);
    client.setQueryData(skillListOptions(false).queryKey, (existing = []) =>
      existing.filter((item) => item.id !== summary.id),
    );
    void client.invalidateQueries({ queryKey: ["skills"] });
    setSelection(null);
    setToast("Skill archived");
  }

  function handleRestored(summary: SkillSummary) {
    updateCachedDetailState(summary);
    client.setQueryData(skillListOptions(true).queryKey, (existing = []) =>
      existing.filter((item) => item.id !== summary.id),
    );
    void client.invalidateQueries({ queryKey: ["skills"] });
    setArchived(false);
    setSelection({ kind: "skill", id: summary.id });
    setToast("Skill restored");
  }

  /** Updates the list only. A write to the cached detail would count as a read of it. */
  function applyEnabledChange(summary: SkillSummary) {
    client.setQueryData(skillListOptions(false).queryKey, (existing) =>
      existing?.map((item) => (item.id === summary.id ? summary : item)),
    );
    void client.invalidateQueries({ queryKey: ["skills"] });
  }

  /** Saves the switch at once. It never touches the open editor's draft or the selection. */
  async function setSkillEnabled(skill: Pick<SkillSummary, "id" | "name">, enabled: boolean) {
    if (togglingRef.current) return;
    togglingRef.current = true;
    setTogglingId(skill.id);
    setToggleError(null);
    try {
      applyEnabledChange(await hub.setSkillEnabled(skill.id, enabled));
      setToast(
        enabled
          ? `${skill.name} is on. Agents can choose it from their next turn.`
          : `${skill.name} is off. Agents will not use it from their next turn.`,
      );
    } catch (error) {
      setToggleError(String(error));
    } finally {
      togglingRef.current = false;
      setTogglingId(null);
    }
  }

  const listLoading = listQuery.isPending && !listError;
  const listFailed = listError !== null && listQuery.data === undefined;
  const showLibraryEmpty = !creating && !listLoading && !listFailed && !archived && skills.length === 0;

  /** The detail pane: the editor, or the state that stands in until it has a skill to edit. */
  function renderDetail() {
    if (creating) {
      return (
        <SkillEditor
          key="new"
          skill={null}
          enabled={false}
          toggling={false}
          onToggleEnabled={setSkillEnabled}
          onEditStart={handleEditStart}
          onSaved={handleSaved}
          onLoadLatest={handleLoadLatest}
          onArchived={handleArchived}
          onRestored={handleRestored}
          onDiscardNew={() => setSelection(null)}
        />
      );
    }
    if (listLoading) {
      return (
        <div className="empty-state">
          <p className="muted small">Loading skills…</p>
        </div>
      );
    }
    if (listFailed) {
      return (
        <div className="empty-state" role="alert">
          <p className="small err">Could not load skills: {listError}</p>
          <button type="button" className="btn" onClick={() => void listQuery.refetch()}>
            Retry
          </button>
        </div>
      );
    }
    if (showLibraryEmpty) {
      return (
        <div className="empty-state">
          <div className="empty-icon" aria-hidden="true">
            {Icon.book(24)}
          </div>
          <h2>No skills yet</h2>
          <p className="soft small">
            Reusable Markdown instructions. Turn a skill on and agents use it when it fits.
          </p>
          <button type="button" className="pri" onClick={startNewSkill}>
            {Icon.plus(16)}
            <span>New skill</span>
          </button>
        </div>
      );
    }
    if (archived && skills.length === 0) {
      return (
        <div className="empty-state">
          <p className="muted small">No archived skills.</p>
        </div>
      );
    }
    if (!selectedSkill) {
      return (
        <div className="empty-state">
          <p className="muted small">No matching skills.</p>
        </div>
      );
    }
    if (detailError) {
      // Nothing reads the detail again while the editor is open, so this never removes a draft.
      return (
        <div className="empty-state" role="alert">
          <p className="small err">Could not load skill: {detailError}</p>
          <button type="button" className="btn" onClick={() => void detailQuery.refetch()}>
            Retry
          </button>
        </div>
      );
    }
    // The editor copies the skill once, when it mounts. A detail cached by an earlier visit can
    // miss newer scripts, so the editor waits for this read.
    if (!detailQuery.isFetchedAfterMount || !detailQuery.data) {
      return (
        <div className="empty-state">
          <p className="muted small">Loading skill…</p>
        </div>
      );
    }
    return (
      <SkillEditor
        key={`skill-${detailQuery.data.id}-${detailQuery.data.archived ? "archived" : "active"}`}
        skill={detailQuery.data}
        enabled={selectedSkill.enabled}
        toggling={togglingId !== null}
        onToggleEnabled={setSkillEnabled}
        onEditStart={handleEditStart}
        onSaved={handleSaved}
        onLoadLatest={handleLoadLatest}
        onArchived={handleArchived}
        onRestored={handleRestored}
        onDiscardNew={() => setSelection(null)}
      />
    );
  }

  return (
    <div className="split-page">
      <aside className="split-list" aria-label={archived ? "Archived skills list" : "Skills list"}>
        <div className="split-list-head">
          <h1>Skills</h1>
          <button
            type="button"
            className="btn-sm"
            style={{ flex: "none" }}
            aria-pressed={creating || undefined}
            onClick={startNewSkill}
          >
            {Icon.plus(15)}
            <span>New skill</span>
          </button>
        </div>
        <p className="split-list-note">Agents choose from skills that are on.</p>

        {toggleError && (
          <div className="row skill-error-bar" role="alert">
            <span className="small err">{toggleError}</span>
            <button type="button" className="btn-sm" onClick={() => setToggleError(null)}>
              Dismiss
            </button>
          </div>
        )}

        <div className="split-list-controls">
          <div className="seg" role="group" aria-label="Skill filter">
            <button type="button" aria-pressed={!archived} onClick={() => switchFilter(false)}>
              Active
            </button>
            <button type="button" aria-pressed={archived} onClick={() => switchFilter(true)}>
              Archived
            </button>
          </div>
          <input
            className="field sm"
            type="search"
            value={search}
            disabled={skills.length === 0 && !search}
            placeholder={archived ? "Search archived…" : "Search skills…"}
            aria-label={archived ? "Search archived skills" : "Search skills"}
            onChange={(event) => setSearch(event.target.value)}
          />
        </div>

        {listLoading && <p className="muted small split-list-empty">Loading skills…</p>}
        {listFailed && (
          <div className="split-list-empty" role="alert">
            <p className="small err">Could not load skills: {listError}</p>
            <button type="button" className="btn-sm" onClick={() => void listQuery.refetch()}>
              Retry
            </button>
          </div>
        )}
        {!listLoading && !listFailed && skills.length === 0 && !creating && (
          <p className="muted small split-list-empty">
            {archived ? "No archived skills." : "No active skills yet."}
          </p>
        )}
        {!listLoading && !listFailed && skills.length > 0 && filteredSkills.length === 0 && !creating && (
          <p className="muted small split-list-empty">No matching skills.</p>
        )}

        {(creating || filteredSkills.length > 0) && (
          <ul className="list split-items">
            {creating && (
              <li>
                <button type="button" className="list-item-btn" aria-current="true">
                  <span className="list-item-title cut">Untitled skill</span>
                  <span className="list-item-meta">Draft · unsaved</span>
                </button>
              </li>
            )}
            {filteredSkills.map((item) => (
              <li key={item.id}>
                <div className={`skill-list-row${!archived && !item.enabled ? " is-off" : ""}`}>
                  <button
                    type="button"
                    className="list-item-btn"
                    aria-current={!creating && item.id === selectedId ? "true" : undefined}
                    onClick={() => setSelection({ kind: "skill", id: item.id })}
                  >
                    <span className="list-item-title cut">{item.name}</span>
                    <span className="list-item-meta">
                      {!archived && !item.enabled && <><span className="skill-state-off">Off</span> · </>}
                      {item.proposed_by && `Proposed by ${item.proposed_by} · `}
                      Revision {item.revision}
                      {(item.document_count ?? 0) > 0 &&
                        ` · ${item.document_count} ${item.document_count === 1 ? "document" : "documents"}`}
                      {(item.script_count ?? 0) > 0 &&
                        ` · ${item.script_count} ${item.script_count === 1 ? "script" : "scripts"}`}
                      {" · "}edited {formatSkillDate(item.updated_at)}
                    </span>
                  </button>
                  {!archived && (
                    <>
                      <SkillSwitch
                        name={item.name}
                        enabled={item.enabled}
                        disabled={togglingId !== null || needsDescription(item)}
                        describedBy={needsDescription(item) ? `skill-switch-hint-${item.id}` : undefined}
                        onToggle={() => void setSkillEnabled(item, !item.enabled)}
                      />
                      {needsDescription(item) && (
                        <span id={`skill-switch-hint-${item.id}`} className="visually-hidden">
                          {NEEDS_DESCRIPTION_HINT}
                        </span>
                      )}
                    </>
                  )}
                </div>
              </li>
            ))}
          </ul>
        )}
      </aside>

      <section className="split-detail" aria-label="Skill editor">
        {renderDetail()}

        {toast && (
          <div className="toast-dock" role="status" aria-live="polite">
            <span className="toast">✓ {toast}</span>
          </div>
        )}
      </section>
    </div>
  );
}
