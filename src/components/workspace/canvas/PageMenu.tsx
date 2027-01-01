import { useState } from "react";
import type { Canvas } from "../../../lib/api";
import { Icon } from "../../../lib/icons";

type Page = Canvas["pages"][number];

/** The button that names the page shown, and its menu of all pages. */
export default function PageMenu({ pages, current, onSelect }: {
  pages: Page[];
  current: Page | undefined;
  onSelect: (name: string) => void;
}) {
  const [open, setOpen] = useState(false);
  return (
    <div className="canvas-pages">
      <button className="btn" aria-haspopup="menu" aria-expanded={open} title={current?.name} onClick={() => setOpen(!open)}>
        <span>{current?.name ?? "No pages"}</span>{Icon.chevronDown(14)}
      </button>
      {open && (
        <div className="menu" role="menu">
          {pages.map((p) => (
            <button key={p.name} className="btn" role="menuitemradio" aria-checked={p.name === current?.name}
              onClick={() => {
                onSelect(p.name);
                setOpen(false);
              }}>
              <span>{p.name}</span><span className="small muted">{p.boards.length}</span>
            </button>
          ))}
          <p className="small muted canvas-menu-note">New page: ask the Designer to write into .strix/canvas/&lt;page&gt;/.</p>
        </div>
      )}
    </div>
  );
}
