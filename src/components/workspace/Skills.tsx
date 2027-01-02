import { useEffect, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import type { SkillDetail, SkillSummary } from "../../lib/api";
import { Icon } from "../../lib/icons";
import { cacheMovedSkill, cacheSavedSkill } from "./skills/skillCache";
import SkillDetailPane, { type SkillEditorHandlers } from "./skills/SkillDetailPane";
import SkillErrorBar from "./skills/SkillErrorBar";
import SkillList from "./skills/SkillList";
import SkillListStatus from "./skills/SkillListStatus";
import { useSkillDetail, useSkillList } from "./skills/useSkillReads";
import { useSkillSwitch } from "./skills/useSkillSwitch";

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
  // A new object per call, so the same text twice restarts the timer.
  const [toast, setToast] = useState<{ message: string } | null>(null);
  const showToast = (message: string) => setToast({ message });
  const toggle = useSkillSwitch(showToast);

  useEffect(() => {
    if (!toast) return;
    const timer = window.setTimeout(() => setToast(null), 1500);
    return () => window.clearTimeout(timer);
  }, [toast]);

  const list = useSkillList(archived, search);
  const creating = selection?.kind === "new";
  const selectedId = shownSkillId(selection, list.skills, list.visible);
  const selectedSkill = list.skills.find((item) => item.id === selectedId);
  const detail = useSkillDetail(selectedId);

  function switchFilter(nextArchived: boolean) {
    setArchived(nextArchived);
    setSelection(null);
  }

  function startNewSkill() {
    setArchived(false);
    setSelection({ kind: "new" });
  }

  function handleEditStart(id: number) {
    setSelection((prev) => (prev?.kind === "skill" && prev.id === id ? prev : { kind: "skill", id }));
  }

  function handleSaved(saved: SkillDetail, wasNew: boolean) {
    cacheSavedSkill(client, saved);
    if (wasNew) setSelection({ kind: "skill", id: saved.id });
    showToast(`Saved - revision ${saved.revision}`);
  }

  function handleArchived(summary: SkillSummary) {
    cacheMovedSkill(client, summary, false);
    setSelection(null);
    showToast("Skill archived");
  }

  function handleRestored(summary: SkillSummary) {
    cacheMovedSkill(client, summary, true);
    setArchived(false);
    setSelection({ kind: "skill", id: summary.id });
    showToast("Skill restored");
  }

  const editor: SkillEditorHandlers = {
    onToggleEnabled: toggle.setSkillEnabled,
    onEditStart: handleEditStart,
    onSaved: handleSaved,
    onLoadLatest: (latest) => cacheSavedSkill(client, latest),
    onArchived: handleArchived,
    onRestored: handleRestored,
    onDiscardNew: () => setSelection(null),
  };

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

        {toggle.error && <SkillErrorBar message={toggle.error} onDismiss={toggle.dismissError} />}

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
            disabled={list.skills.length === 0 && !search}
            placeholder={archived ? "Search archived…" : "Search skills…"}
            aria-label={archived ? "Search archived skills" : "Search skills"}
            onChange={(event) => setSearch(event.target.value)}
          />
        </div>

        <SkillListStatus list={list} archived={archived} creating={creating} />

        {(creating || list.visible.length > 0) && (
          <SkillList
            skills={list.visible}
            creating={creating}
            archived={archived}
            selectedId={selectedId}
            toggling={toggle.togglingId !== null}
            onSelect={(id) => setSelection({ kind: "skill", id })}
            onToggle={(skill, enabled) => void toggle.setSkillEnabled(skill, enabled)}
          />
        )}
      </aside>

      <section className="split-detail" aria-label="Skill editor">
        <SkillDetailPane
          creating={creating}
          archived={archived}
          list={list}
          selected={selectedSkill}
          detail={detail}
          toggling={toggle.togglingId !== null}
          editor={editor}
          onNewSkill={startNewSkill}
        />

        {toast && (
          <div className="toast-dock" role="status" aria-live="polite">
            <span className="toast">✓ {toast.message}</span>
          </div>
        )}
      </section>
    </div>
  );
}
