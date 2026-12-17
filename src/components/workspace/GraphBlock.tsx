import { useEffect, useReducer, useRef, useState, type ReactNode } from "react";
import { graphImage, renderMermaid, zoomLevel, type GraphImage, type ZoomAction } from "../../lib/mermaid";
import ExpandDialog from "./ExpandDialog";
import { CopyButton } from "./markdown/MessageActions";

type Render = { status: "loading" } | { status: "ready"; image: GraphImage } | { status: "failed"; message: string };

/**
 * Last result per source. The timeline remounts rows as they scroll into view, and a placeholder
 * would change the row's height under the reader.
 */
const LAST_RENDERS = new Map<string, Render>();
const LAST_RENDERS_LIMIT = 100;

function rememberRender(code: string, render: Render) {
  LAST_RENDERS.delete(code);
  LAST_RENDERS.set(code, render);
  const oldest = LAST_RENDERS.keys().next();
  if (LAST_RENDERS.size > LAST_RENDERS_LIMIT && !oldest.done) LAST_RENDERS.delete(oldest.value);
}

function Graph({ image, label, zoom }: { image: GraphImage; label: string; zoom: number }) {
  return (
    <div className="md-graph" role="region" aria-label={label} tabIndex={0}>
      <img src={image.url} alt={label} width={Math.round(image.width * zoom)} height={Math.round(image.height * zoom)} />
    </div>
  );
}

/** A Mermaid diagram from a provider reply. `fallback` shows the source when it cannot be drawn. */
export default function GraphBlock({ code, fallback }: { code: string; fallback: (note: string) => ReactNode }) {
  const [render, setRender] = useReducer(
    (_: Render, next: Render) => next,
    code,
    (source): Render => LAST_RENDERS.get(source) ?? { status: "loading" },
  );
  const [expanded, setExpanded] = useState(false);
  const [zoom, changeZoom] = useReducer(zoomLevel, 1);
  const trigger = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    let current = true;
    setRender(LAST_RENDERS.get(code) ?? { status: "loading" });
    // Drawn again even when remembered, so the diagram follows the current theme.
    const finish = (result: Render) => {
      rememberRender(code, result);
      if (current) setRender(result);
    };
    renderMermaid(code).then((svg) => {
      const image = graphImage(svg);
      finish(image ? { status: "ready", image } : { status: "failed", message: "The diagram has no size." });
    }, (error: unknown) => {
      finish({ status: "failed", message: error instanceof Error ? error.message.split("\n")[0] : "Could not draw the diagram." });
    });
    return () => { current = false; };
  }, [code]);

  if (render.status === "failed") return <>{fallback(`Could not draw this diagram: ${render.message}`)}</>;
  if (render.status === "loading") return <div className="md-frame"><div className="md-frame-head"><span>Graph · drawing…</span></div></div>;

  const title = "Graph · Mermaid";
  const step = (action: ZoomAction, label: string, text: string) => (
    <button type="button" className="mini-act" aria-label={label} onClick={() => changeZoom(action)}>{text}</button>
  );
  return (
    <div className="md-frame">
      <div className="md-frame-head">
        <span>{title}</span>
        <CopyButton text={code} />
        <button type="button" className="mini-act" ref={trigger} aria-haspopup="dialog"
          // WebKit does not focus a button on click, so focus it first or the dialog cannot return focus here.
          onClick={() => { trigger.current?.focus(); setExpanded(true); }}>Expand</button>
      </div>
      <Graph image={render.image} label={title} zoom={1} />
      {expanded && (
        <ExpandDialog title={title} onClose={() => setExpanded(false)} actions={<>
          {step("out", "Zoom out", "−")}
          {step("reset", "Reset zoom", `${Math.round(zoom * 100)}%`)}
          {step("in", "Zoom in", "+")}
          <CopyButton text={code} />
        </>}>
          <Graph image={render.image} label={title} zoom={zoom} />
        </ExpandDialog>
      )}
    </div>
  );
}
