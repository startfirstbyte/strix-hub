/** Một lần gọi công cụ đã xong (hoạt động đang chạy hoặc lưu trong việc). */
export interface ToolRun {
  tool: string;
  detail: string;
  seconds: number;
}

/** Dòng công cụ đã gộp: các lần gọi liền nhau cùng công cụ và cùng chi tiết thành một dòng. */
export interface ToolRow extends ToolRun {
  count: number;
}

// Đường dẫn tuyệt đối (Windows `C:\…`, UNC `\\…` hoặc Unix `/…`) có ít nhất hai phần, đứng
// đầu một từ: không cắt nhầm đường dẫn tương đối (`src/a/b`) hay URL (`http://…`).
const ABS_PATH = /(?<=^|[\s"'=(])(?:[A-Za-z]:[\\/]|\\\\|\/)(?:[^\\/\s"'`|<>]+[\\/])+[^\\/\s"'`|<>]*/g;

/**
 * Chi tiết rút gọn cho dòng hoạt động: đường dẫn tuyệt đối chỉ còn hai phần cuối
 * (`workspace/Chat.tsx`), khoảng trắng gom về một dòng. Bản đầy đủ để ở tooltip.
 */
export function shortDetail(detail: string): string {
  return detail
    .replace(ABS_PATH, (p) => {
      const parts = p.split(/[\\/]+/).filter(Boolean);
      return parts.length > 2 ? `…/${parts.slice(-2).join("/")}` : p;
    })
    .replace(/\s+/g, " ")
    .trim();
}

/** Gộp các lần gọi liền nhau giống hệt nhau (ví dụ bốn lần Edit cùng file) thành một dòng ×N. */
export function groupRuns(runs: ToolRun[]): ToolRow[] {
  const rows: ToolRow[] = [];
  for (const r of runs) {
    const prev = rows[rows.length - 1];
    if (prev && prev.tool === r.tool && prev.detail === r.detail) {
      prev.count += 1;
      prev.seconds += r.seconds;
    } else {
      rows.push({ ...r, count: 1 });
    }
  }
  return rows;
}
