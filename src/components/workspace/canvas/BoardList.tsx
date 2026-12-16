import type { BoardGroup } from "./groupBoards";

/** Side list of the page's artboards by group. */
export default function BoardList({ groups, selected, onPick }: {
  groups: BoardGroup[];
  selected?: string;
  onPick: (file: string) => void;
}) {
  return (
    <nav className="board-list" aria-label="Artboards">
      {groups.map((g) => (
        <div key={g.key}>
          <div className="board-list-title small muted">{g.title} <span>{g.items.length}</span></div>
          <ul>
            {g.items.map((b) => (
              <li key={b.file}>
                <button className="btn" title={b.file} aria-current={b.file === selected ? "true" : undefined}
                  onClick={() => onPick(b.file)}>
                  <span>{b.file.replace(/\.html$/i, "")}</span>
                </button>
              </li>
            ))}
          </ul>
        </div>
      ))}
    </nav>
  );
}
