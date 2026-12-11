/** Once the call to the tool is complete (activated running or saved in action). */
export interface ToolRun {
  tool: string;
  detail: string;
  seconds: number;
}

/** The toolbar is bundled: the calls are connected to the toolbar and the same details into a single line. */
export interface ToolRow extends ToolRun {
  count: number;
}

// The absolute path (Windows `C:\…` , UNC `\\…` , or Unix `/…` ) has at least
// two parts, headed by a word: do not cross the relative path (`src/a/b`) or URL (`http://…`).
const ABS_PATH = /(?<=^|[\s"'=(])(?:[A-Za-z]:[\\/]|\\\\|\/)(?:[^\\/\s"'`|<>]+[\\/])+[^\\/\s"'`|<>]*/g;

/**
 * Summary of the action line: the absolute path is just the last two sections
 * (`workspace/Chat.tsx`), the white space is piled into a line.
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

/** Collect the same consecutive calls (e.g. four times Edit the same file) into a line ×N. */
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
