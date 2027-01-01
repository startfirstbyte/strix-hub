import { useEffect, useEffectEvent, useMemo, useState } from "react";
import { canvasUrl, hub, type Canvas as CanvasData, type Member } from "../../lib/api";
import type { CanvasRef } from "../../lib/canvasRef";
import { useHubQuery } from "../../stores/hubQueries";
import BoardFullscreen from "./canvas/BoardFullscreen";
import BoardGroups from "./canvas/BoardGroups";
import BoardList from "./canvas/BoardList";
import CanvasBar from "./canvas/CanvasBar";
import CanvasToolbar from "./canvas/CanvasToolbar";
import { groupBoards } from "./canvas/groupBoards";
import PageMenu from "./canvas/PageMenu";
import { useAskDesigner } from "./canvas/useAskDesigner";
import { useCanvasViewport, type Tool } from "./canvas/useCanvasViewport";
import { useCommentDraft } from "./canvas/useCommentDraft";
import { usePanDrag } from "./canvas/usePanDrag";
import ZoomControls from "./canvas/ZoomControls";

type Page = CanvasData["pages"][number];

/** Below this window width the artboard list starts hidden, so it does not squeeze the canvas. */
const LIST_OPEN_MIN_WIDTH = 1440;
/** The widest .side-panel in styles/room-info.css. */
const ROOM_INFO_WIDTH = 280;

/** Whether the artboard list shows: as the window allows, until the user shows or hides it. */
function useArtboardList(besideInfo: boolean | undefined) {
  const [startWidth] = useState(() => window.innerWidth);
  // Null until the user shows or hides the list.
  const [choice, setChoice] = useState<boolean | null>(null);
  const open = choice ?? startWidth - (besideInfo ? ROOM_INFO_WIDTH : 0) >= LIST_OPEN_MIN_WIDTH;
  return { open, toggle: () => setChoice(!open) };
}

/** The page shown: the first one until the user selects another. */
function useShownPage(pages: Page[]) {
  const [page, setPage] = useState<string | null>(null);

  // Pin the initial page so a newly added page earlier in the list cannot steal selection.
  useEffect(() => {
    // eslint-disable-next-line react-hooks/set-state-in-effect -- pins the first page once the canvas has loaded.
    if (!page && pages[0]) setPage(pages[0].name);
  }, [page, pages]);

  return { current: pages.find((p) => p.name === page) ?? pages[0], setPage };
}

/** A short notice over the canvas. */
function useFlash() {
  const [flash, setFlash] = useState<{ message: string } | null>(null);

  useEffect(() => {
    if (!flash) return;
    const timer = window.setTimeout(() => setFlash(null), 2500);
    return () => window.clearTimeout(timer);
  }, [flash]);

  return { message: flash?.message, say: (message: string) => setFlash({ message }) };
}

/** Shows the artboard of each new `reveal`, from a fresh read of the canvas. */
function useRevealBoard(
  reveal: CanvasRef | null | undefined,
  canvas: { reload: () => Promise<boolean>; getData: () => CanvasData | null },
  show: (ref: CanvasRef, data: CanvasData | null) => void,
) {
  // The cached list can miss an artboard written a moment ago, so read the canvas again first.
  const reloadCanvas = useEffectEvent(async () => (await canvas.reload()) ? canvas.getData() : null);
  const showBoard = useEffectEvent(show);
  useEffect(() => {
    if (!reveal) return;
    let stale = false;
    void reloadCanvas().then((data) => {
      if (!stale) showBoard(reveal, data);
    });
    return () => { stale = true; };
  }, [reveal]);
}

/** The artboard Run opens: the one selected (click Select, or pick it in the list), by default the first. */
function runTarget(page: Page | undefined, selected: string | null) {
  return page?.boards.find((x) => x.file === selected) ?? page?.boards[0];
}

/** The dialog that runs one artboard of `page`. Nothing when the page no longer has it. */
function RunningBoard({ code, page, file, version, sizeOf, onClose }: {
  code: string;
  page: Page;
  file: string;
  version: number;
  sizeOf: ReturnType<typeof useCanvasViewport>["sizeOf"];
  onClose: () => void;
}) {
  const board = page.boards.find((x) => x.file === file);
  if (!board) return null;
  return (
    <BoardFullscreen title={board.file.replace(/\.html$/i, "")} src={canvasUrl(code, page.name, board.file, board.version ?? version)}
      size={sizeOf(board)}
      onClose={onClose} />
  );
}

/** The canvas on the right chat: each artboard is an iframe sandbox loading through `strixcanvas://`. */
export default function CanvasPanel(props: {
  code: string;
  version: number;
  full: boolean;
  /** Mounted but not shown: Room info has its place in a narrow window. */
  hidden?: boolean;
  /** Room info is open next to the canvas. */
  besideInfo?: boolean;
  members?: Member[];
  /** An artboard to show: each new object selects it, also when it names the board shown before. */
  reveal?: CanvasRef | null;
  onExpand: () => void;
  onClose: () => void;
}) {
  const { code } = props;
  const canvas = useHubQuery(["room", code, "canvas"], () => hub.canvas(code), 3000);
  const pages = useMemo(() => canvas.data?.pages ?? [], [canvas.data?.pages]);
  const { current, setPage } = useShownPage(pages);
  const [selected, setSelected] = useState<string | null>(null);
  const [tool, setTool] = useState<Tool>("select");
  const list = useArtboardList(props.besideInfo);
  const version = canvas.data?.version ?? props.version;
  const boards = current?.boards ?? [];
  const pageName = current?.name;

  const viewport = useCanvasViewport(boards, pageName, tool);
  const {
    vp, setVp, areaRef, boardsRef, touchedRef, resetView, fullscreen, setFullscreen, fit, focusBoard, zoomBy, sizeOf,
  } = viewport;
  const flash = useFlash();
  const comment = useCommentDraft(code, pageName, flash.say);
  const ask = useAskDesigner(code, pageName, props.members, flash.say);
  const pan = usePanDrag(tool, { vp, setVp, touchedRef });

  function pickBoard(file: string) {
    setFullscreen(null);
    setSelected(file);
    focusBoard(file);
  }

  function selectPage(name: string) {
    resetView();
    setPage(name);
    setSelected(null);
    comment.setDraft(null);
    // The Ask draft now points at the new page.
    if (name !== pageName) ask.retarget();
  }

  useRevealBoard(props.reveal, canvas, (ref, data) => {
    if (!data) {
      flash.say("Could not load the canvas");
      return;
    }
    if (!data.pages.some((p) => p.name === ref.page && p.boards.some((b) => b.file === ref.file))) {
      flash.say(`${ref.page}/${ref.file} is not in the canvas`);
      return;
    }
    setFullscreen(null);
    if (ref.page !== pageName) selectPage(ref.page);
    setSelected(ref.file);
    focusBoard(ref.file);
  });

  const target = runTarget(current, selected);
  const targetFile = target?.file;

  return (
    <section className="canvas" aria-label="Canvas" hidden={props.hidden}>
      <CanvasBar listOpen={list.open} onToggleList={list.toggle} target={target} onRun={setFullscreen}
        full={props.full} onExpand={props.onExpand} onClose={props.onClose}>
        <PageMenu pages={pages} current={current} onSelect={selectPage} />
      </CanvasBar>
      <div className="canvas-body">
        {list.open && current && (
          <BoardList groups={groupBoards(boards, (b) => sizeOf(b).w)} selected={targetFile} onPick={pickBoard} />
        )}
        <div className="canvas-area" ref={areaRef} style={{ cursor: pan.cursor }} {...pan.handlers}>
          {!current ? (
            <div className="empty">
              <p>No designs yet.</p>
              <p className="small">Agents write HTML into <code>.strix/canvas/&lt;page&gt;/&lt;Name&gt;.html</code> in the project folder. Ask the Designer to start.</p>
            </div>
          ) : (
            <div className="boards" ref={boardsRef} style={{ transform: `translate(${vp.x}px, ${vp.y}px) scale(${vp.s})` }}>
              <BoardGroups viewport={viewport} comment={comment} code={code} page={current} version={version}
                tool={tool} highlighted={targetFile} onSelect={setSelected} />
            </div>
          )}
          {fullscreen && current && (
            <RunningBoard code={code} page={current} file={fullscreen} version={version} sizeOf={sizeOf}
              onClose={() => setFullscreen(null)} />
          )}
          <CanvasToolbar tool={tool} onTool={setTool} onFit={fit} ask={ask} />
          <ZoomControls scale={vp.s} onZoomBy={zoomBy} onFit={fit} />
          {flash.message && <div className="event canvas-flash">{flash.message}</div>}
        </div>
      </div>
    </section>
  );
}
