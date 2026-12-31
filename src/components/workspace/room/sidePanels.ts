// Pure rules for the panels beside the chat, without runtime imports so `node --test` can load them directly.

export type SidePanel = "info" | "canvas" | "preview";

export interface SidePanels {
  /** Panels the user opened, the last opened one at the end. */
  opened: readonly SidePanel[];
  /** The panel sliding out. It keeps its place in the layout until the slide ends. */
  closing: SidePanel | null;
}

export const NO_SIDE_PANELS: SidePanels = { opened: [], closing: null };

/** Chat 320 + divider 7 + Room info 240 + divider 7 + Canvas 320, the narrowest panes in styles/chat.css and room-info.css. */
export const BOTH_PANELS_MIN_WIDTH = 894;

/** The panels a stored value opened, in order. Anything else in it is dropped. */
export function parseOpenedPanels(value: unknown): SidePanel[] {
  if (!Array.isArray(value)) return [];
  const panels = value.filter((panel): panel is SidePanel => panel === "info" || panel === "canvas");
  return [...new Set(panels)];
}

/** Without room for both panels, only the last opened one shows. */
export function shownPanels({ opened }: SidePanels, bothFit: boolean): readonly SidePanel[] {
  if (!bothFit) return opened.slice(-1);
  const latest = opened.filter((panel) => panel !== "info").at(-1);
  return opened.filter((panel) => panel === "info" || panel === latest);
}

export function openPanel(panels: SidePanels, panel: SidePanel): SidePanels {
  if (!panels.closing && panels.opened.at(-1) === panel) return panels;
  return { opened: [...panels.opened.filter((other) => other !== panel), panel], closing: null };
}

/** Closing the only panel that shows also closes the one behind it, so the chat gets its room back. */
export function closePanel(panels: SidePanels, panel: SidePanel, bothFit: boolean): SidePanels {
  if (!shownPanels(panels, bothFit).includes(panel)) return panels;
  const opened = bothFit ? panels.opened.filter((other) => other !== panel) : [];
  const swap = panel !== "info" && opened.some((other) => other !== "info");
  return { opened, closing: swap ? null : panel };
}

export function finishClosing(panels: SidePanels): SidePanels {
  return panels.closing ? { ...panels, closing: null } : panels;
}
