import { Icon } from "../../../lib/icons";
import type { useAskDesigner } from "./useAskDesigner";
import type { Tool } from "./useCanvasViewport";

function AskDesigner({ ask }: { ask: ReturnType<typeof useAskDesigner> }) {
  if (!ask.open) return <button className="btn canvas-ask-open" onClick={ask.show}>Ask Designer</button>;
  return (
    <form className="row" onSubmit={(e) => { e.preventDefault(); ask.send(); }}>
      <input className="field canvas-ask" autoFocus value={ask.text}
        onChange={(e) => ask.write(e.target.value)}
        placeholder={`Ask ${ask.mention}`}
        onKeyDown={(e) => { if (e.key === "Escape") ask.hide(); }} />
      <button className="pri" disabled={ask.pending || !ask.text.trim()}>Send</button>
    </form>
  );
}

/** The floating toolbar: the pointer tools, fit, and Ask Designer. */
export default function CanvasToolbar({ tool, onTool, onFit, ask }: {
  tool: Tool;
  onTool: (tool: Tool) => void;
  onFit: () => void;
  ask: ReturnType<typeof useAskDesigner>;
}) {
  return (
    <div className="toolbar" onPointerDown={(e) => e.stopPropagation()}>
      <button className="btn icon-btn" aria-pressed={tool === "select"} aria-label="Select" title="Select: click an artboard to pick it for Run" onClick={() => onTool("select")}>{Icon.select()}</button>
      <button className="btn icon-btn" aria-pressed={tool === "pan"} aria-label="Pan" title="Pan" onClick={() => onTool("pan")}>{Icon.hand()}</button>
      <button className="btn icon-btn" aria-pressed={tool === "comment"} aria-label="Comment" title="Comment" onClick={() => onTool("comment")}>{Icon.comment()}</button>
      <button className="btn icon-btn" aria-label="Fit to view" title="Fit to view (Shift+1)" onClick={onFit}>{Icon.target()}</button>
      <span className="toolbar-sep" />
      <AskDesigner ask={ask} />
    </div>
  );
}
