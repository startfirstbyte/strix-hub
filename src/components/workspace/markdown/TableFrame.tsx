import { useRef, useState, type ReactNode } from "react";
import type { Tokens } from "marked";
import ExpandDialog from "../ExpandDialog";
import { inline } from "./inline";
import { CopyButton } from "./MessageActions";

function cell(c: Tokens.TableCell, i: number, header: boolean): ReactNode {
  const style = c.align ? { textAlign: c.align } : undefined;
  return header ? <th key={i} style={style}>{inline(c.tokens)}</th> : <td key={i} style={style}>{inline(c.tokens)}</td>;
}

export default function TableFrame({ table }: { table: Tokens.Table }) {
  const [expanded, setExpanded] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const columns = table.header.length;
  const rows = table.rows.length;
  const title = `Table · ${columns} column${columns === 1 ? "" : "s"} × ${rows} row${rows === 1 ? "" : "s"}`;
  const content = (
    <div className="md-table" role="region" aria-label={title} tabIndex={0}>
      <table>
        <thead><tr>{table.header.map((c, j) => cell(c, j, true))}</tr></thead>
        <tbody>{table.rows.map((r, j) => <tr key={j}>{r.map((c, k) => cell(c, k, false))}</tr>)}</tbody>
      </table>
    </div>
  );
  return (
    <div className="md-frame">
      <div className="md-frame-head">
        <span>{title}</span>
        <CopyButton text={table.raw} />
        <button type="button" className="mini-act" ref={trigger} aria-haspopup="dialog"
          onClick={() => {
            // WebKit may skip focus on click. Give the dialog a trigger to restore focus to.
            trigger.current?.focus();
            setExpanded(true);
          }}>Expand</button>
      </div>
      {content}
      {expanded && (
        <ExpandDialog title={title} actions={<CopyButton text={table.raw} />} onClose={() => setExpanded(false)}>
          {content}
        </ExpandDialog>
      )}
    </div>
  );
}
