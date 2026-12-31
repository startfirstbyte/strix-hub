import { useState, type ReactNode } from "react";
import type { Tokens } from "marked";
import ExpandButton from "../preview/ExpandButton";
import ExpandDialog from "../ExpandDialog";
import { inline } from "./inline";
import { CopyButton } from "./MessageActions";

function cell(c: Tokens.TableCell, i: number, header: boolean): ReactNode {
  const style = c.align ? { textAlign: c.align } : undefined;
  return header ? <th key={i} style={style}>{inline(c.tokens)}</th> : <td key={i} style={style}>{inline(c.tokens)}</td>;
}

export function tableTitle(table: Tokens.Table) {
  const columns = table.header.length;
  const rows = table.rows.length;
  return `Table · ${columns} column${columns === 1 ? "" : "s"} × ${rows} row${rows === 1 ? "" : "s"}`;
}

export function TableContent({ table }: { table: Tokens.Table }) {
  return (
    <div className="md-table" role="region" aria-label={tableTitle(table)} tabIndex={0}>
      <table>
        <thead><tr>{table.header.map((c, j) => cell(c, j, true))}</tr></thead>
        <tbody>{table.rows.map((r, j) => <tr key={j}>{r.map((c, k) => cell(c, k, false))}</tr>)}</tbody>
      </table>
    </div>
  );
}

export default function TableFrame({ table }: { table: Tokens.Table }) {
  const [expanded, setExpanded] = useState(false);
  const title = tableTitle(table);
  const content = <TableContent table={table} />;
  return (
    <div className="md-frame">
      <div className="md-frame-head">
        <span>{title}</span>
        <CopyButton text={table.raw} />
        <ExpandButton item={{ kind: "table", table }} onDialog={() => setExpanded(true)} />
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
