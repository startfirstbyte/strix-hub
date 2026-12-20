import type { CanvasBoard } from "../../../lib/api";

export type BoardGroup = {
  /** Unique across named and device groups, so a topic called "Desktop" cannot collide with the device one. */
  key: string;
  title: string;
  items: CanvasBoard[];
  columns: number;
};

const KINDS = ["Desktop", "Tablet", "Mobile"] as const;
export function kindOf(width: number): (typeof KINDS)[number] {
  if (width <= 600) return "Mobile";
  if (width <= 1100) return "Tablet";
  return "Desktop";
}

/** Topic groups by name, one row each; then boards without a topic by device width, in near-square grids. */
export function groupBoards(boards: CanvasBoard[], widthOf: (board: CanvasBoard) => number): BoardGroup[] {
  const topics = [...new Set(boards.flatMap((b) => b.group ?? []))]
    .sort((a, b) => a.localeCompare(b, undefined, { numeric: true }));
  const named = topics.map((title) => {
    const items = boards.filter((b) => b.group === title);
    return { key: `topic:${title}`, title, items, columns: items.length };
  });
  const rest = boards.filter((b) => !b.group);
  const devices = KINDS.map((title) => {
    const items = rest.filter((b) => kindOf(widthOf(b)) === title);
    return { key: `device:${title}`, title, items, columns: Math.ceil(Math.sqrt(items.length)) };
  });
  return [...named, ...devices.filter((g) => g.items.length > 0)];
}
