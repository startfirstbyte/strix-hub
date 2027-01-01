import type { Canvas } from "../../../lib/api";
import Artboard from "./Artboard";
import type { useCommentDraft } from "./useCommentDraft";
import type { Tool, useCanvasViewport } from "./useCanvasViewport";

/** The artboards of one page, by group. */
export default function BoardGroups({ viewport, comment, code, page, version, tool, highlighted, onSelect }: {
  viewport: ReturnType<typeof useCanvasViewport>;
  comment: ReturnType<typeof useCommentDraft>;
  code: string;
  page: Canvas["pages"][number];
  /** For boards that an older Hub sends without a version of their own. */
  version: number;
  tool: Tool;
  /** The artboard Run opens, outlined when there is more than one. */
  highlighted: string | undefined;
  onSelect: (file: string) => void;
}) {
  const { groups, sizeOf, live, vp, setFullscreen } = viewport;
  const { draft, setDraft, pending, send } = comment;
  return groups.map((g) => (
    <div key={g.key} className="board-group">
      <div className="group-title">{g.title} <span>{g.items.length}</span></div>
      <div className="board-grid" style={{ gridTemplateColumns: `repeat(${g.columns}, max-content)` }}>
        {g.items.map((board) => {
          const size = sizeOf(board);
          const drafting = draft?.file === board.file && draft.page === page.name;
          return (
            <Artboard
              key={board.file}
              board={board}
              code={code}
              page={page.name}
              version={board.version ?? version}
              width={size.w}
              height={size.h}
              scale={vp.s}
              tool={tool}
              live={live[`${page.name}/${board.file}`]}
              highlighted={page.boards.length > 1 && board.file === highlighted}
              draft={drafting ? draft : null}
              setDraft={setDraft}
              pending={drafting && pending}
              onComment={drafting ? send : undefined}
              onSelect={onSelect}
              onFullscreen={setFullscreen}
            />
          );
        })}
      </div>
    </div>
  ));
}
