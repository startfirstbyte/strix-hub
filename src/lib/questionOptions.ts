// Reads the choices an agent offers as an `Option | Impact | Recommendation` Markdown table.
// This module has no runtime imports and uses erasable TypeScript syntax so `node --test` can
// load it directly. See questionOptions.test.mjs.

export interface QuestionOption {
  label: string;
  impact: string;
  recommended: boolean;
}

export interface ParsedQuestion {
  /** The question without the table that became choices. */
  body: string;
  options: QuestionOption[];
}

const HEADER = ["option", "impact", "recommendation"];
const FENCE_OPEN = /^\s*(`{3,}(?=[^`]*$)|~{3,})/;
const FENCE_CLOSE = /^\s*(`{3,}|~{3,})\s*$/;

/** The cells of one table row. An escaped pipe stays in its cell, and the outer pipes are optional. */
function cells(line: string): string[] {
  const row = line.trim().replace(/^\|/, "");
  const parts = row.split(/(?<!\\)\|/);
  if (parts.length > 1 && !parts[parts.length - 1].trim()) parts.pop();
  return parts.map((cell) => cell.replace(/\\\|/g, "|").trim());
}

/** The text of a cell without its inline Markdown. Code and escaped characters are kept as written. */
function plain(cell: string): string {
  const literals: string[] = [];
  const hold = (text: string) => `\uE000${literals.push(text) - 1}\uE000`;
  return cell
    .replace(/(`+)\s?([\s\S]*?)\s?\1(?!`)|\\([!-/:-@[-`{-~])/g,
      (_match, _ticks, code: string | undefined, escaped: string | undefined) => hold(code ?? escaped ?? ""))
    .replace(/<br\s*\/?>/gi, " ")
    .replace(/!?\[([^\]]*)\](?:\([^)]*\)|\[[^\]]*\])/g, "$1")
    .replace(/(\*\*|~~)(?=\S)(.*?\S)\1/g, "$2")
    .replace(/(?<![\p{L}\p{N}])__(?=\S)(.*?\S)__(?![\p{L}\p{N}])/gu, "$1")
    .replace(/\*(?=\S)([^*]*[^*\s])\*/g, "$1")
    .replace(/(?<![\p{L}\p{N}])_(?=\S)(.*?\S)_(?![\p{L}\p{N}])/gu, "$1")
    .replace(/\uE000(\d+)\uE000/g, (_match, index: string) => literals[Number(index)])
    .trim();
}

function isHeader(line: string, delimiter: string): boolean {
  if (!line.includes("|") || /^ {4}/.test(line)) return false;
  const names = cells(line).map((cell) => plain(cell).toLowerCase());
  if (names.length !== HEADER.length || !HEADER.every((name, i) => names[i] === name)) return false;
  const rules = cells(delimiter);
  return rules.length === HEADER.length && rules.every((rule) => /^:?-+:?$/.test(rule));
}

/** The line index of the first matching table header outside fenced code, or -1. */
function findTable(lines: string[]): number {
  let fence = "";
  for (let i = 0; i < lines.length; i++) {
    if (fence) {
      const close = FENCE_CLOSE.exec(lines[i])?.[1];
      if (close && close.startsWith(fence)) fence = "";
      continue;
    }
    fence = FENCE_OPEN.exec(lines[i])?.[1] ?? "";
    if (!fence && isHeader(lines[i], lines[i + 1] ?? "")) return i;
  }
  return -1;
}

function isRow(line: string): boolean {
  return /(?<!\\)\|/.test(line) && !/^\s{0,3}(?:[>#]|```|~~~)/.test(line);
}

function option(line: string): QuestionOption {
  const [label = "", impact = "", recommendation = ""] = cells(line);
  const verdict = plain(recommendation).replace(/^[^\p{L}\p{N}]+/u, "");
  return {
    label: plain(label),
    impact: plain(impact),
    recommended: verdict.toLowerCase().startsWith("recommended"),
  };
}

export function parseQuestion(text: string): ParsedQuestion {
  const lines = text.split(/\r?\n/);
  const start = findTable(lines);
  if (start < 0) return { body: text, options: [] };
  let end = start + 2;
  while (end < lines.length && isRow(lines[end])) end++;
  const options = lines.slice(start + 2, end).map(option).filter((choice) => choice.label);
  if (!options.length) return { body: text, options };
  const before = lines.slice(0, start).join("\n").trimEnd();
  const after = lines.slice(end).join("\n").replace(/^(?:[ \t]*\n)+/, "").trimEnd();
  return { body: [before, after].filter(Boolean).join("\n\n"), options };
}
