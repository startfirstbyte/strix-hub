import { useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import type { Pr } from "../../lib/api";
import { Icon } from "../../lib/icons";

type PrFilter = "all" | "agents";

function isOpenPr(pr: Pr) {
  return pr.state === "open" || pr.state === "draft";
}

function hasProblem(pr: Pr) {
  return isOpenPr(pr) && (pr.checks === "fail" || pr.conflict);
}

function PrStateIcon({ pr }: { pr: Pr }) {
  if (pr.state === "merged") return Icon.merge(16);
  return hasProblem(pr) ? Icon.xCircle(16) : Icon.pr(16);
}

function OpenPrStatus({ pr }: { pr: Pr }) {
  return (
    <>
      {pr.state === "draft" && <span>Draft</span>}
      {pr.checks === "fail" && <span className="err">Checks failing: {pr.failing}</span>}
      {pr.checks === "pending" && <span className="warn">Checks running</span>}
      {pr.checks === "pass" && <span>Checks passed</span>}
      {pr.conflict && <span className="err">Merge conflict</span>}
      {pr.review === "approved" && <span>Approved</span>}
      {pr.review === "changes_requested" && <span className="err">Changes requested</span>}
    </>
  );
}

function rowModifier(pr: Pr) {
  if (hasProblem(pr)) return " is-err";
  if (pr.state === "merged") return " is-merged";
  if (pr.state === "closed") return " is-closed";
  return "";
}

function PrRow({ pr }: { pr: Pr }) {
  return (
    <li className={`pr-row${rowModifier(pr)}`}>
      <PrStateIcon pr={pr} />
      <button type="button" className="pr-open" onClick={() => pr.url && void openUrl(pr.url)}>
        <span className="pr-title">{pr.title || `PR #${pr.number}`}</span>
        <span className="pr-meta">
          <span>#{pr.number}</span>
          <span className="add">+{pr.additions}</span>
          <span className="del">−{pr.deletions}</span>
          {isOpenPr(pr)
            ? <OpenPrStatus pr={pr} />
            : <span>{pr.state === "merged" ? "Merged" : "Closed"}</span>}
          {pr.comments > 0 && <span className="pr-comments">{Icon.comment(12)}{pr.comments}</span>}
        </span>
      </button>
    </li>
  );
}

function PrRows({ prs }: { prs: Pr[] }) {
  if (prs.length === 0) return null;
  return (
    <ul className="pr-list">
      {prs.map((pr) => <PrRow key={`${pr.repo}#${pr.number}`} pr={pr} />)}
    </ul>
  );
}

export default function PullRequests({ prs }: { prs: Pr[] }) {
  const [filter, setFilter] = useState<PrFilter>("all");
  const [expanded, setExpanded] = useState(false);

  if (prs.length === 0) return <p className="small muted">No pull requests linked to this room.</p>;

  const shown = prs.filter((pr) => filter === "all" || pr.linked_by !== "branch");
  const finished = shown.filter((pr) => !isOpenPr(pr));
  const finishedLabel = finished.every((pr) => pr.state === "merged") ? "merged" : "merged or closed";

  return (
    <>
      <div className="seg" role="group" aria-label="Filter pull requests">
        <button type="button" aria-pressed={filter === "all"} onClick={() => setFilter("all")}>All</button>
        <button type="button" aria-pressed={filter === "agents"} onClick={() => setFilter("agents")}>By agents</button>
      </div>
      {shown.length === 0 && <p className="small muted">No pull requests linked by agents.</p>}
      <PrRows prs={shown.filter(isOpenPr)} />
      {finished.length > 0 && (
        <>
          {expanded && <PrRows prs={finished} />}
          <button type="button" className="btn side-more" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
            {expanded ? `Hide ${finishedLabel}` : `Show ${finished.length} ${finishedLabel}`}
          </button>
        </>
      )}
    </>
  );
}
