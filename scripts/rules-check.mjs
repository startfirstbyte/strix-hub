#!/usr/bin/env node
// Checks the lines a change adds against the clean code rules that a machine can test and that
// Clippy and ESLint do not already enforce. Only added lines are checked, so existing code does
// not block a change. Each finding names the playbook rule, so an agent of any provider can fix it.
//
// Usage:
//   node scripts/rules-check.mjs            # diff from the merge base with origin/main
//   node scripts/rules-check.mjs --staged   # staged changes (pre-commit)
//   node scripts/rules-check.mjs --base <ref>
//
// Silence one line with a reason: `// rules-check: allow <rule-id> <reason>` on that line or the
// line above it. A suppression without a reason is itself a finding.

import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const RUST = "docs/playbooks/code/rust-clean-code.md#implementation-rules";
const TS = "docs/playbooks/code/typescript-clean-code.md#implementation-rules";
const SHARED = "docs/playbooks/code/index.md#shared-rules";

const isRustSource = (file) => file.endsWith(".rs") && !/(^|\/)tests?(\.rs|\/)/.test(file);
const isTsSource = (file) => /^src\/.*\.(ts|tsx)$/.test(file) && !file.includes(".test.");
const isFrontendSource = (file) => isTsSource(file) || /^src\/.*\.mjs$/.test(file);

/** Each rule tests one added line. `level: "error"` fails the check; `"warn"` only reports. */
export const RULES = [
  {
    id: "rust-5-wildcard-arm",
    level: "warn",
    applies: isRustSource,
    test: (line) => /^\s*_\s*=>/.test(line),
    message: "A `_ =>` arm hides new variants from the compiler. List each variant when matching a closed set.",
    rule: `${RUST} (Rust 5)`,
  },
  {
    id: "rust-7-discarded-result",
    level: "warn",
    applies: isRustSource,
    test: (line) => /^\s*let\s+_\s*=/.test(line),
    message: "`let _ =` discards a result. Handle or log the error, or comment why dropping it is safe.",
    rule: `${RUST} (Rust 7)`,
  },
  {
    id: "rust-11-private-log",
    level: "error",
    applies: isRustSource,
    test: (line) =>
      /\b(trace|debug|info|warn|error)!\s*\(/.test(line) &&
      /[?%]?\b(token|secret|password|command|cmd|body|content|prompt|note|notes|title|message_text)\b\s*[,)=]/.test(line),
    message: "The log looks like it carries private text (token, command, body, note, title). Log names, IDs, counts and outcomes only.",
    rule: `${RUST} (Rust 11)`,
  },
  {
    id: "rust-11-debug-format",
    level: "warn",
    applies: isRustSource,
    test: (line) => /\b(trace|debug|info|warn|error)!\s*\(.*(\{:\?\}|\{:#\?\}|\?[a-z_]+\s*[,)])/.test(line),
    message: "The log uses a value's `Debug` output. If the type can hold free text, log a static name instead.",
    rule: `${RUST} (Rust 11)`,
  },
  {
    id: "ts-6-non-null-assertion",
    level: "warn",
    applies: isTsSource,
    test: (line) => /[\w)\]]!(\.|\)|;|,|\[)/.test(stripStrings(line).replace(/!==?/g, " ")),
    message: "Non-null assertion `!`. Prefer an explicit null check.",
    rule: `${TS} (TS 6)`,
  },
  {
    id: "ts-6-double-cast",
    level: "error",
    applies: isTsSource,
    test: (line) => /\bas\s+unknown\s+as\b/.test(line),
    message: "`as unknown as` bypasses the type check. Narrow the `unknown` value instead.",
    rule: `${TS} (TS 6)`,
  },
  {
    id: "ts-7-raw-hub-call",
    level: "error",
    applies: (file) => isTsSource(file) && !file.startsWith("src/lib/api"),
    test: (line) => /\b(invoke\s*[<(]|fetch\s*\()/.test(line),
    message: "Raw Hub call. Use the typed `hub` methods from `src/lib/api.ts`.",
    rule: `${TS} (TS 7)`,
  },
  {
    id: "ts-12-index-key",
    level: "warn",
    applies: (file) => file.endsWith(".tsx"),
    test: (line) => /\bkey=\{\s*(i|idx|index)\s*\}/.test(line),
    message: "The list key is an index. Use a stable domain ID when rows can move, appear or disappear.",
    rule: `${TS} (TS 12)`,
  },
  {
    id: "ts-2-jsx-in-ts",
    level: "error",
    applies: (file) => /^src\/.*\.ts$/.test(file),
    test: (line) => /return\s*\(?\s*<[A-Za-z]/.test(line) || /=>\s*\(?\s*<[A-Z][A-Za-z]*[\s/>]/.test(line),
    message: "A `.ts` file contains JSX. Rename it to `.tsx`.",
    rule: `${TS} (TS 2)`,
  },
  {
    id: "frontend-console",
    level: "error",
    applies: isFrontendSource,
    test: (line) => /\bconsole\.(log|debug|info)\s*\(/.test(line),
    message: "Leftover `console.log`. Remove it or surface the error to the user.",
    rule: `${TS} (TS 13)`,
  },
  {
    id: "shared-todo-without-issue",
    level: "warn",
    applies: (file) => isRustSource(file) || isFrontendSource(file),
    test: (line) => /\/\/.*\b(TODO|FIXME|XXX|HACK)\b/.test(line) && !/(#\d+|github\.com\/\S+\/issues\/\d+)/.test(line),
    message: "TODO without an issue. Link an issue or do the work now.",
    rule: `${SHARED}`,
  },
];

function stripStrings(line) {
  return line.replace(/"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|`(?:\\.|[^`\\])*`/g, '""');
}

const ALLOW = /rules-check:\s*allow\s+([\w-]+)(\s+\S.*)?$/;

/**
 * Parses a unified diff (`git diff -U1`) into added lines with their file, line number and the
 * line just above, which may carry a suppression.
 */
export function parseAddedLines(diff) {
  const added = [];
  let file = null;
  let lineNo = 0;
  let previous = "";
  for (const raw of diff.split("\n")) {
    if (raw.startsWith("+++ ")) {
      // Git ends the header with a tab when the path holds a space.
      file = raw.startsWith("+++ b/") ? raw.slice(6).replace(/\t$/, "") : null;
      continue;
    }
    const hunk = /^@@ -\d+(?:,\d+)? \+(\d+)/.exec(raw);
    if (hunk) {
      lineNo = Number(hunk[1]);
      previous = "";
      continue;
    }
    if (!file || raw.startsWith("--- ")) continue;
    if (raw.startsWith("+")) {
      added.push({ file, line: lineNo, text: raw.slice(1), previous });
      previous = raw.slice(1);
      lineNo += 1;
    } else if (raw.startsWith(" ")) {
      previous = raw.slice(1);
      lineNo += 1;
    }
  }
  return added;
}

/**
 * Returns the 1-based line where a Rust file's inline `#[cfg(test)]` module starts, or `Infinity`.
 * By convention that module closes the file, so every later line is test code.
 */
export function inlineTestStart(content) {
  const lines = content.split("\n");
  for (let i = 0; i < lines.length; i += 1) {
    if (!/^\s*#\[cfg\(test\)\]/.test(lines[i])) continue;
    const next = lines.slice(i + 1).find((line) => !/^\s*(#\[|\/\/|$)/.test(line)) ?? "";
    if (/^\s*(pub(\([^)]*\))?\s+)?mod\s+\w+\s*\{/.test(next)) return i + 1;
  }
  return Infinity;
}

/** True when a Rust line lies in the inline test module that closes its file. */
const inInlineTest = (entry, testStarts) =>
  entry.file.endsWith(".rs") && entry.line >= (testStarts.get(entry.file) ?? Infinity);

/** The findings of one added line: a suppression without a reason, then each rule it breaks. */
function findingsOf(entry, rules) {
  const findings = [];
  const allow = ALLOW.exec(entry.text) ?? ALLOW.exec(entry.previous);
  if (allow && !allow[2]) {
    findings.push({ ...location(entry), id: "suppression-without-reason", level: "error",
      message: "`rules-check: allow` needs a reason after the rule id.", rule: SHARED });
  }
  const silenced = allow?.[2] ? allow[1] : null;
  for (const rule of rules) {
    if (rule.id === silenced || !rule.applies(entry.file) || !rule.test(entry.text)) continue;
    findings.push({ ...location(entry), id: rule.id, level: rule.level, message: rule.message, rule: rule.rule });
  }
  return findings;
}

/**
 * Returns findings for the added lines. Suppressions without a reason become findings.
 * `testStarts` maps a Rust file to the line where its inline test module starts; Rust rules skip
 * lines from there on, as they skip `tests.rs`.
 */
export function checkLines(lines, rules = RULES, testStarts = new Map()) {
  return lines
    .filter((entry) => !inInlineTest(entry, testStarts))
    .flatMap((entry) => findingsOf(entry, rules));
}

const location = ({ file, line, text }) => ({ file, line, text: text.trim() });

function git(args) {
  // core.quotePath=false keeps non-ASCII paths unquoted in diff headers.
  return execFileSync("git", ["-c", "core.quotePath=false", ...args], { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
}

function resolveBase(explicit) {
  if (explicit) return explicit;
  for (const ref of ["origin/main", "main"]) {
    try {
      return git(["merge-base", "HEAD", ref]).trim();
    } catch {
      // Try the next candidate; a fresh clone may lack origin/main.
    }
  }
  return "HEAD";
}

// R and C keep lines added to a renamed or copied file in the check.
const DIFF = ["diff", "-U1", "--no-color", "--no-ext-diff", "--diff-filter=ACMR"];

/** `git diff --no-index` exits 1 when the files differ, which is the expected case here. */
function diffUntracked(file) {
  try {
    return git([...DIFF.slice(0, -1), "--no-index", "--", "/dev/null", file]);
  } catch (error) {
    if (error.status === 1 && typeof error.stdout === "string") return error.stdout;
    throw error;
  }
}

function readDiff(argv) {
  if (argv.includes("--staged")) return git([...DIFF, "--cached"]);
  const baseIndex = argv.indexOf("--base");
  const base = resolveBase(baseIndex >= 0 ? argv[baseIndex + 1] : undefined);
  // Working tree against the base, plus new files git does not track yet, so all uncommitted
  // work by an agent is checked.
  const untracked = git(["ls-files", "--others", "--exclude-standard", "-z"]).split("\0").filter(Boolean);
  return [git([...DIFF, base]), ...untracked.map(diffUntracked)].join("\n");
}

/** Reads each changed Rust file in the version under check and finds its inline test module. */
function readTestStarts(lines, staged) {
  const starts = new Map();
  for (const file of new Set(lines.map((entry) => entry.file).filter((file) => file.endsWith(".rs")))) {
    try {
      starts.set(file, inlineTestStart(staged ? git(["show", `:${file}`]) : readFileSync(file, "utf8")));
    } catch {
      // A file that cannot be read is checked as production code.
    }
  }
  return starts;
}

function report(findings) {
  for (const f of findings) {
    const tag = f.level === "error" ? "ERROR" : "warn ";
    process.stdout.write(`${tag} ${f.file}:${f.line} [${f.id}] ${f.message}\n      ${f.text}\n      → ${f.rule}\n`);
  }
  const errors = findings.filter((f) => f.level === "error").length;
  process.stdout.write(`rules-check: ${errors} error, ${findings.length - errors} warning\n`);
  return errors;
}

function main(argv) {
  const lines = parseAddedLines(readDiff(argv));
  const findings = checkLines(lines, RULES, readTestStarts(lines, argv.includes("--staged")));
  process.exitCode = report(findings) > 0 ? 1 : 0;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  main(process.argv.slice(2));
}
