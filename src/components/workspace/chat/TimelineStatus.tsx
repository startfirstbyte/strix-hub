import type { Member } from "../../../lib/api";

function emptyHint(isLabels: boolean, master?: Member) {
  if (isLabels) {
    if (master) return `Describe what you need. ${master.label} plans and splits the work.`;
    return "Describe what you need.";
  }
  if (master) return "Describe what you need. Master answers and brings in other agents.";
  return "Add a Master agent first with the button at the top right, then describe what you need.";
}

export default function TimelineStatus({ loading, failed, empty, isLabels, master }: {
  loading: boolean;
  failed: boolean;
  empty: boolean;
  isLabels?: boolean;
  master?: Member;
}) {
  if (loading && failed) return null;
  if (loading) return <div className="empty" style={{ height: 240 }} role="status">Loading messages…</div>;
  if (!empty) return null;
  return (
    <div className="empty" style={{ height: 240 }}>
      <p>No messages yet.</p>
      <p className="small">{emptyHint(!!isLabels, master)}</p>
    </div>
  );
}
