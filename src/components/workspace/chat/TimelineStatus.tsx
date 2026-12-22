import type { Member } from "../../../lib/api";

function emptyHint(master?: Member) {
  if (master) return `Describe what you need. ${master.label} plans and splits the work.`;
  return "Describe what you need.";
}

export default function TimelineStatus({ loading, failed, empty, master }: {
  loading: boolean;
  failed: boolean;
  empty: boolean;
  master?: Member;
}) {
  if (loading && failed) return null;
  if (loading) return <div className="empty" style={{ height: 240 }} role="status">Loading messages…</div>;
  if (!empty) return null;
  return (
    <div className="empty" style={{ height: 240 }}>
      <p>No messages yet.</p>
      <p className="small">{emptyHint(master)}</p>
    </div>
  );
}
