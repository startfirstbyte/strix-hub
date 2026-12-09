import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { roleColor, type ActivityStep, type Member } from "../../lib/api";
import { Icon } from "../../lib/icons";
import { groupRuns, shortDetail } from "../../lib/activity";

const STEP_LABEL: Record<ActivityStep["status"], string> = {
  pending: "Pending",
  in_progress: "In progress",
  done: "Done",
};

const STEP_ICON: Record<ActivityStep["status"], () => ReactNode> = {
  pending: () => Icon.dashCircle(16),
  in_progress: () => Icon.spinner(16),
  done: () => Icon.check(16),
};

function duration(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  if (s < 60) return `${s}s`;
  const two = (n: number) => String(n).padStart(2, "0");
  if (s < 3600) return `${Math.floor(s / 60)}m ${two(s % 60)}s`;
  return `${Math.floor(s / 3600)}h ${two(Math.floor((s % 3600) / 60))}m`;
}

const nowSeconds = () => Math.floor(Date.now() / 1000);

/** Đồng hồ riêng một component để mỗi giây chỉ vẽ lại con số, không vẽ lại cả thẻ hay khung chat. */
function Elapsed({ since }: { since: number }) {
  const [now, setNow] = useState(nowSeconds);
  useEffect(() => {
    // Nhịp 500 ms để con số không nhảy cóc khi timer trễ; giá trị không đổi thì React không vẽ lại.
    const t = window.setInterval(() => setNow(nowSeconds()), 500);
    return () => window.clearInterval(t);
  }, []);
  return <span className="act-time">{duration(now - since)}</span>;
}

/**
 * Tiến độ một lượt của agent do Strix mở: thẻ danh sách bước (nếu có), dưới là dòng công cụ đang
 * chạy; bấm dòng đó để xem các việc vừa làm. Hub chưa gửi `activity` thì chỉ còn "is working…".
 */
export default function AgentActivity({ member }: { member: Member }) {
  const [open, setOpen] = useState(false);
  const recentList = useRef<HTMLUListElement>(null);
  const atEnd = useRef(true);
  const name = member.role ?? member.label;
  const activity = member.activity;
  const recent = activity?.recent ?? [];
  const last = recent[recent.length - 1];

  // Danh sách xếp cũ trước: mở ra thì đứng ở việc mới nhất, đang cuộn lên đọc thì để yên.
  useLayoutEffect(() => {
    const el = recentList.current;
    if (el && atEnd.current) el.scrollTop = el.scrollHeight;
  }, [open, recent.length, last?.tool, last?.detail]);

  if (!activity) {
    return <div className="event" role="status">{name} is working…</div>;
  }

  const { steps, current } = activity;
  const color = roleColor(member.role);
  const listId = `act-recent-${member.id}`;

  return (
    <div className="act">
      {/* Vùng thông báo chỉ chứa chữ cố định; đồng hồ nằm ngoài để trình đọc màn hình không đọc mỗi giây. */}
      <span className="sr" role="status">{name} is working…</span>
      {steps.length > 0 && (
        <div className="act-card" role="group" aria-label={`${name} progress`}>
          <div className="act-name" style={{ color }}>{name}</div>
          <ul className="act-steps">
            {steps.map((s, i) => (
              <li key={i} className={`act-step is-${s.status}`}>
                <span className="act-ic">{STEP_ICON[s.status]()}</span>
                <span className="sr">{STEP_LABEL[s.status]}: </span>
                <span className="act-title">{s.title}</span>
              </li>
            ))}
          </ul>
        </div>
      )}
      <button type="button" className="act-line" aria-expanded={open} aria-controls={open ? listId : undefined}
        onClick={() => { atEnd.current = true; setOpen(!open); }}>
        {steps.length === 0 && <b className="act-who" style={{ color }}>{name}</b>}
        {current ? (
          <>
            <span className="act-tool">Running {current.tool}</span>
            {current.detail && <span className="act-detail mono" title={current.detail}>{shortDetail(current.detail)}</span>}
          </>
        ) : (
          <span className="act-tool">Thinking…</span>
        )}
        {/* key: đổi công cụ thì đồng hồ dựng lại, không dùng lại mốc "bây giờ" cũ. */}
        <Elapsed key={current ? current.started_at : "think"} since={current?.started_at ?? activity.started_at} />
        <span className="act-chevron">{Icon.chevronDown(14)}</span>
      </button>
      {open && (recent.length === 0 ? (
        <div id={listId} className="act-empty small muted">No finished tool calls yet.</div>
      ) : (
        <ul id={listId} className="act-recent" ref={recentList} tabIndex={0} aria-label={`Recent actions by ${name}`}
          onScroll={(e) => { const el = e.currentTarget; atEnd.current = el.scrollHeight - el.scrollTop - el.clientHeight < 8; }}>
          {groupRuns(recent).map((r, i) => (
            <li key={i}>
              <span className="act-tool">{r.tool}</span>
              <span className="act-detail mono" title={r.detail}>{shortDetail(r.detail)}</span>
              {r.count > 1 && <span className="act-count">×{r.count}</span>}
              {r.seconds >= 1 && <span className="act-time">{duration(r.seconds)}</span>}
            </li>
          ))}
        </ul>
      ))}
    </div>
  );
}
