import { createContext, useContext } from "react";
import { canRenderGraph, isMermaidLang } from "../../../lib/mermaid";
import GraphBlock from "../GraphBlock";
import { CopyButton } from "./MessageActions";

/** Diagrams are drawn only in provider replies. User messages show diagram source as code. */
export const GraphContext = createContext(false);

function CodeBlock({ code, lang, note }: { code: string; lang?: string; note?: string }) {
  const label = (lang ?? "").trim().split(/\s+/)[0];
  return (
    <div className="code-block">
      <div className="cb-head">
        <span className="cb-lang mono">{label || "text"}</span>
        {note && <span className="cb-note">{note}</span>}
        <CopyButton text={code} />
      </div>
      <pre className="mono"><code>{code}</code></pre>
    </div>
  );
}

export function CodeOrGraph({ code, lang }: { code: string; lang?: string }) {
  const graphs = useContext(GraphContext);
  if (!graphs || !isMermaidLang(lang) || !canRenderGraph(code)) return <CodeBlock code={code} lang={lang} />;
  return <GraphBlock code={code} fallback={(note) => <CodeBlock code={code} lang={lang} note={note} />} />;
}
