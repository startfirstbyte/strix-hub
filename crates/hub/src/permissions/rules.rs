use super::MAX_INPUT_JSON_BYTES;
use super::policy::{edit_path, is_edit_tool};
use anyhow::{Result, bail};
use rusqlite::{Transaction, params};
use serde_json::{Value, json};

/// Shell tools use `Name(<command>)` rules and the same safety checks.
fn is_shell_tool(tool: &str) -> bool {
    matches!(tool, "Bash" | "PowerShell")
}

/// Read-only or coordinated (Skill, Task, Agent) tools: bare-knuckled (no scrolling)
/// Because it doesn't run commands or edit files.
fn is_read_only_tool(name: &str) -> bool {
    matches!(
        name,
        "Read" | "Glob" | "Grep" | "LS" | "NotebookRead" | "WebFetch" | "WebSearch" | "TodoWrite"
            // It doesn't run commands or edit files on its own; the inside is still in its own right.
            | "Skill" | "Task" | "Agent"
    )
}

/// `mcp__<server>__<tool>` names one MCP tool; `mcp__<server>` or a wildcard covers the whole server.
fn is_specific_mcp_tool(name: &str) -> bool {
    name.strip_prefix("mcp__")
        .and_then(|rest| rest.split_once("__"))
        .is_some_and(|(server, tool)| !server.is_empty() && !tool.is_empty() && !name.contains('*'))
}

/// Commands with a link, diversion or downline located outside of the flash: cannot be wrapped in the rule
/// `git commit -m "<message>"` is not a syntax command.
///
/// In the single blink, every character is a letter. In the double blink, `$(...)` and backtick are still running the command so they're still running.
/// Always lean toward the "machine" when Bash and PowerShell understand differently:
/// - `\` outside flashing stands in front of the link, diversion, down line or flashing is combined: Bash considers
///   It's an output character, and PowerShell considers it to be a letter, so I'm not sure where the command line is.
///   `\` before the other character is the letter (Windows `C:\a\b`);
/// - in the `\` binary, there is no release (PowerShell);
/// - Bash's `$'...'` sequence (in which `\'` escapes blinking) is coupled;
/// - the unlocked flash is a blink.
pub(super) fn is_compound(cmd: &str) -> bool {
    scan_compound(cmd, false)
}

fn scan_compound(cmd: &str, allow_escaped_backticks: bool) -> bool {
    let mut quote: Option<char> = None;
    let mut chars = cmd.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some('\''), '\'') | (Some('"'), '"') => quote = None,
            (Some('\''), _) => {}
            // Unix Bash treats a backslash before a double-quoted backtick as literal text.
            // Keep shared rule suggestions and Always checks conservative across shells.
            (Some('"'), '\\') if allow_escaped_backticks && chars.peek() == Some(&'`') => {
                chars.next();
            }
            (_, '`') => return true,
            (_, '$') if chars.peek() == Some(&'(') => return true,
            // In binary flicks, `\"` (and `\\` ) Bash is considered to be a slip and PowerShell considers `\`
            // to be a letter: the two sides deviate from the shutter, so it should be considered a coupling.
            (Some('"'), '\\') if matches!(chars.peek(), Some('"' | '\\')) => return true,
            (Some(_), _) => {}
            (None, '$') if chars.peek() == Some(&'\'') => return true,
            (None, '\\')
                if chars.peek().is_some_and(|n| {
                    matches!(n, '\n' | '\r' | ';' | '|' | '&' | '>' | '<' | '\'' | '"')
                }) =>
            {
                return true;
            }
            (None, '\'' | '"') => quote = Some(c),
            (None, '\n' | '\r' | ';' | '|' | '&' | '>' | '<') => return true,
            (None, _) => {}
        }
    }
    quote.is_some()
}

pub(super) fn str_field<'a>(input: &'a Value, names: &[&str]) -> &'a str {
    names
        .iter()
        .find_map(|n| input.get(*n).and_then(Value::as_str))
        .unwrap_or("")
}

/// Available to the user: Bash command, file path, or parameter summary.
pub(super) fn command_of(tool: &str, input: &Value) -> String {
    let direct = if is_edit_tool(tool) {
        str_field(input, &["file_path", "notebook_path", "path"])
    } else {
        str_field(
            input,
            &["command", "file_path", "notebook_path", "path", "url"],
        )
    };
    if !direct.trim().is_empty() {
        return direct.trim().to_string();
    }
    match input {
        Value::Null => String::new(),
        Value::Object(o) if o.is_empty() => String::new(),
        Value::String(s) => s.trim().to_string(),
        other => other.to_string(),
    }
}

pub(super) fn claude_edit_summary(tool: &str, input: &Value) -> Result<String> {
    let path = edit_path(input);
    let valid_edit = |edit: &Value| {
        edit["old_string"].is_string()
            && edit["new_string"].is_string()
            && edit.get("replace_all").is_none_or(Value::is_boolean)
    };
    let complete = match tool {
        "Edit" => valid_edit(input),
        "Write" => input["content"].is_string(),
        "MultiEdit" => input["edits"]
            .as_array()
            .is_some_and(|edits| !edits.is_empty() && edits.iter().all(valid_edit)),
        "NotebookEdit" => {
            let mode = input["edit_mode"].as_str().unwrap_or("replace");
            (mode == "insert" || input["cell_id"].as_str().is_some_and(|s| !s.is_empty()))
                && match mode {
                    "delete" => true,
                    "insert" | "replace" => input["new_source"].is_string(),
                    _ => false,
                }
        }
        _ => false,
    };
    if path.trim().is_empty() || !complete {
        bail!("Provide the target path and complete {tool} changes for review.");
    }
    // Preserve whitespace, edit order and operation-specific flags in the review.
    let summary = format!(
        "{tool} {}\n{}",
        json!(path),
        serde_json::to_string_pretty(input)?
    );
    if summary.len() > MAX_INPUT_JSON_BYTES {
        bail!(
            "The {tool} approval exceeds Strix's {MAX_INPUT_JSON_BYTES}-byte review limit. Split the edit and retry."
        );
    }
    Ok(summary)
}

/// Claude's rule suggests a one-time stop.
///
/// The rule is never broader than the original command: Bash and PowerShell take the first two.
/// (`npx tsc:*`), the one-word or syntax command matches the original command, never
/// `Bash(*)`. The empty command for the naked name, which is the naked name of the executing instrument is too wide so
/// was rejected by `check_rule`.
pub(crate) fn suggest_rule(tool: &str, input: &Value) -> String {
    let tool = tool.trim();
    if is_shell_tool(tool) {
        let cmd = str_field(input, &["command"]).trim();
        return if cmd.is_empty() {
            tool.into()
        } else {
            shell_rule(tool, cmd)
        };
    }
    if is_edit_tool(tool) {
        let kind = if tool == "Write" { "Write" } else { "Edit" };
        let path = str_field(input, &["file_path", "notebook_path", "path"]).trim();
        return if path.is_empty() {
            tool.to_string()
        } else {
            format!("{kind}({path})")
        };
    }
    tool.to_string()
}

fn has_meta(word: &str) -> bool {
    word.contains(['*', '(', ')', '"', '\'', ','])
}

/// The pre-order has a dangerous variation: the pre-order matching rule (`git push:*`) also runs
/// `git push --force`, should only be matched in the correct order.
/// Includes the aliases of `rm`/`Remove-Item` (`rmdir`, `rd`, `erase`, `ri`) because of PowerShell
/// And CMD runs under that name.
const RISKY_PREFIXES: &[&[&str]] = &[
    &["git", "push"],
    &["git", "reset"],
    &["git", "clean"],
    &["git", "checkout"],
    &["git", "branch"],
    &["git", "rebase"],
    &["rm"],
    &["rmdir"],
    &["rd"],
    &["del"],
    &["erase"],
    &["remove-item"],
    &["ri"],
    &["npm", "publish"],
    &["cargo", "publish"],
];

/// The words of a command line, typically written as `RISKY_PREFIXES`: omit `sudo`/`env`...,
/// the path and `.exe` of the command name, selecting the entire node of the git (`git -C dir push` → `git push`).
fn risky_words(seg: &str) -> Vec<String> {
    let mut w: Vec<String> = segment_words(seg)
        .into_iter()
        .map(str::to_lowercase)
        .collect();
    if let Some(first) = w.first_mut() {
        let base = first.rsplit(['/', '\\']).next().unwrap_or(first);
        *first = base.strip_suffix(".exe").unwrap_or(base).to_string();
    }
    if w.first().is_some_and(|f| f == "git") {
        let mut i = 1;
        while i < w.len() {
            if matches!(w[i].as_str(), "-c" | "--git-dir" | "--work-tree") {
                i += 2;
            } else if w[i].starts_with('-') {
                i += 1;
            } else {
                break;
            }
        }
        w.drain(1..i.min(w.len()));
    }
    w
}

/// The order (known as the single order) begins with a prefix with a dangerous variation.
fn has_risky_prefix(cmd: &str) -> bool {
    let w = risky_words(cmd);
    RISKY_PREFIXES
        .iter()
        .any(|p| w.len() >= p.len() && w.iter().zip(p.iter()).all(|(a, b)| a == b))
}

/// Extract the argument of a `Bash(...)`, `PowerShell(...)`, or `command(...)` rule.
/// Preserve the `*` and `:*` suffixes.
fn raw_inner(rule: &str) -> Option<&str> {
    let r = rule.trim();
    ["Bash(", "PowerShell(", "command("]
        .iter()
        .find_map(|p| r.strip_prefix(p)?.strip_suffix(')'))
        .map(str::trim)
}

/// The rule has a wildcard in which the fixed part is a risk prefix, or a shorter/better slope relative to the
/// Z`git push:*`, `git push origin *`, `git:*`, `git pus*`, `rm:*`. This is the rule.
/// to run both hazardous variants (`git push --force`), so should not be "always permitted".
pub(super) fn wildcard_covers_risky(rule: &str) -> bool {
    let Some(inner) = raw_inner(rule) else {
        return false;
    };
    // Antigravity's `command(git)` matches all commands named `git` : it is considered to have a `*` at the end. It matches
    // the command name exactly, does not follow the name header, so it never "shuts" (`command(r)` is not `rm` ).
    let agy = rule.trim().starts_with("command(");
    let star = if agy {
        Some(inner.len())
    } else {
        inner.find('*')
    };
    let Some(star) = star else {
        return false;
    };
    // Just consider the command line containing `*`: `cd dir && git push *` is `git push *` after the link.
    let raw = inner[..star]
        .rsplit([';', '|', '&', '\n', '\r', '`', '(', ')', '{', '}'])
        .next()
        .unwrap_or("");
    // `*` is attached to the end (`git pus*`): from which it starts knocking, possibly the head of the `push`.
    let partial = !agy && !raw.ends_with(|c: char| c == ':' || c.is_whitespace());
    let w = risky_words(raw.trim_end_matches(|c: char| c == ':' || c.is_whitespace()));
    if w.is_empty() {
        return true;
    }
    RISKY_PREFIXES.iter().any(|p| {
        // The prefixes at the end must match correctly; the prefixes at the end must match correctly, or the prefixes must match correctly.
        let n = w.len().min(p.len());
        let last_ok = if w.len() <= p.len() && partial {
            p[n - 1].starts_with(w[n - 1].as_str())
        } else {
            p[n - 1] == w[n - 1]
        };
        w[..n - 1].iter().zip(p.iter()).all(|(a, b)| a == b) && last_ok
    })
}

/// Migration v10: deletes Claude's "always allow" rule of joining the safe precedent
/// from the previous (`git push:*`...), report to the remaining open rooms of the project (or the latest room if
/// The anti-gravity rule remains:
/// They're in the configuration file that the machine uses.
pub(crate) fn revoke_risky_prefix_rules(tx: &Transaction<'_>) -> Result<()> {
    let rules: Vec<(i64, i64, String)> = tx
        .prepare(
            "SELECT id, project_id, rule FROM permission_rules
             WHERE provider = 'claude_code' AND scope = 'always' ORDER BY id",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut by_project: std::collections::BTreeMap<i64, Vec<String>> = Default::default();
    for (id, project, rule) in rules {
        if !wildcard_covers_risky(&rule) {
            continue;
        }
        tx.execute("DELETE FROM permission_rules WHERE id = ?1", [id])?;
        let list = by_project.entry(project).or_default();
        if !list.contains(&rule) {
            list.push(rule);
        }
    }
    for (project, list) in by_project {
        let body = format!(
            "Strix revoked permission rules that matched unsafe command variants: {}. These rules also allowed `git push --force`, `rm -rf`. Agents will request permission for specific commands again.",
            list.join(", ")
        );
        tx.execute(
            "INSERT INTO messages(room_id, kind, body)
             SELECT id, 'event', ?2 FROM rooms
             WHERE project_id = ?1
               AND (status = 'open'
                    OR (NOT EXISTS (SELECT 1 FROM rooms o WHERE o.project_id = ?1 AND o.status = 'open')
                        AND id = (SELECT max(l.id) FROM rooms l WHERE l.project_id = ?1)))",
            params![project, body],
        )?;
    }
    Ok(())
}

fn is_eval_command(cmd: &str) -> bool {
    let base = cmd.rsplit(['/', '\\']).next().unwrap_or(cmd);
    let name = base
        .strip_suffix(".exe")
        .unwrap_or(base)
        .to_ascii_lowercase();
    SHELL_SINKS.contains(&name.as_str())
        || matches!(
            name.as_str(),
            "cmd" | "python" | "python3" | "py" | "node" | "ruby" | "perl" | "php" | "deno" | "bun"
        )
}

fn shell_rule(tool: &str, cmd: &str) -> String {
    let words: Vec<&str> = cmd.split_whitespace().collect();
    // Keep the blank space: adding together will change the sequence in the blink of
    // an eye (`echo "a b"`), the rule no longer matches the actual command.
    let exact = || format!("{tool}({})", cmd.trim());
    let rule = if is_compound(cmd) {
        // Keep the commands, don't standardize the white space.
        format!("{tool}({cmd})")
    } else if has_risky_prefix(cmd) {
        // `git push:*` for both `git push --force`: just match the original order.
        exact()
    } else {
        match words.as_slice() {
            [] => tool.to_string(),
            [_] => exact(),
            [a, b, ..] if !has_meta(a) && !has_meta(b) && !b.starts_with('-') => {
                format!("{tool}({a} {b}:*)")
            }
            // Claude splits `--allowedTools` on commas, so `check_rule` rejects rules containing them.
            // For a command argument such as `-Context 0,2`, fall back to a command prefix
            // that the user can approve.
            [a, b, ..]
                if cmd.contains(',') && !is_eval_command(a) && !has_meta(a) && !has_meta(b) =>
            {
                format!("{tool}({a} {b}:*)")
            }
            [a, ..] if cmd.contains(',') && !is_eval_command(a) && !has_meta(a) => {
                format!("{tool}({a}:*)")
            }
            _ => exact(),
        }
    };
    if rule_too_broad(&rule) {
        tool.into()
    } else {
        rule
    }
}

// -------------------------------------------------------------------- separate the order of the merger

/// Shell control keyword: commands that contain them cannot be securely separated.
const SHELL_KEYWORDS: &[&str] = &[
    "for", "while", "until", "if", "then", "else", "elif", "fi", "case", "esac", "do", "done",
    "function", "select", "foreach", "!",
];

/// The redirection token (`>`, `2>&1`, `>out.txt`, `&>`, `<`, `2>$null`...): `Some(true)` When you're
/// I need the next token to go.`>` I got it. `out.txt`), `Some(false)` When it's enough. `*>` (all flow)
/// It's only redirected with PowerShell; with Bash `*` it's glob.
fn redirect_token(tok: &str, powershell: bool) -> Option<bool> {
    let t = tok
        .trim_start_matches(|c: char| c.is_ascii_digit() || c == '&' || (powershell && c == '*'));
    if !t.starts_with(['>', '<']) {
        return None;
    }
    let rest = t.trim_start_matches(['>', '<']);
    // `>&1`, `2>&1`Copy the fd, that's enough. `>& file` (Bash scores both stdout and stderr): We need a target.
    let rest = rest.strip_prefix('&').unwrap_or(rest);
    Some(rest.is_empty())
}

fn push_word(seg: &mut Vec<String>, word: &mut String) {
    if !word.is_empty() {
        seg.push(std::mem::take(word));
    }
}

/// Divide the merge command into single commands: drop the link (`;`, `|`, `||`, `&&`, `&`, downline) and
/// The redirection token (`2>&1`, `> file`); the chain in the flash remains the same.
///
/// `None` when not securely separated: `$(...)`, backtick, `<(...)`, heredoc, group `{}`/`()`,
/// Loops or conditions, flashes that don't close, or where Bash and PowerShell understand differently.
/// (`\` before the conjunction or blink, `\"` in double blink, `$'...'`), similar to `is_compound`.
/// In PowerShell (`powershell`), the single `&` is a command-calling mathematician and therefore not separated.
pub(super) fn split_compound(cmd: &str, powershell: bool) -> Option<Vec<String>> {
    let chars: Vec<char> = cmd.chars().collect();
    let mut segs: Vec<Vec<String>> = vec![vec![]];
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        i += 1;
        match quote {
            Some('\'') => {
                word.push(c);
                if c == '\'' {
                    quote = None;
                }
                continue;
            }
            Some(_) => {
                if c == '`'
                    || (c == '$' && next == Some('('))
                    || (c == '\\' && matches!(next, Some('"' | '\\')))
                {
                    return None;
                }
                word.push(c);
                if c == '"' {
                    quote = None;
                }
                continue;
            }
            None => {}
        }
        let seg = segs.last_mut()?;
        match c {
            '\'' | '"' => {
                quote = Some(c);
                word.push(c);
            }
            '`' | '(' | ')' | '{' | '}' => return None,
            '$' if matches!(next, Some('(' | '\'')) => return None,
            '\\' if next.is_some_and(|n| {
                matches!(n, '\n' | '\r' | ';' | '|' | '&' | '>' | '<' | '\'' | '"')
            }) =>
            {
                return None;
            }
            '\n' | '\r' | ';' => {
                push_word(seg, &mut word);
                segs.push(vec![]);
            }
            '|' => {
                // `>|` (noclobber belt) is not a connecting pipe.
                if word.ends_with('>') {
                    return None;
                }
                push_word(seg, &mut word);
                if next == Some('|') {
                    i += 1;
                }
                segs.push(vec![]);
            }
            '&' if next == Some('&') => {
                push_word(seg, &mut word);
                i += 1;
                segs.push(vec![]);
            }
            // `&>file`, `2>&1`: belongs to the redirection token.
            '&' if next == Some('>') || word.ends_with(['>', '<']) => word.push(c),
            // PowerShell: `&` is the command operator (`& "C:\x.exe" a`), drop it and
            // the rule no longer matches the actual command; keep the text.
            '&' if powershell => return None,
            // Bash: The last `&` command (`sleep 5 &`) is to run that command background;
            // leaving it the rule no longer matches the command, so keep the text intact.
            '&' if chars[i..].iter().all(|c| c.is_whitespace()) => return None,
            // Bash: Run back to the next command.
            '&' => {
                push_word(seg, &mut word);
                segs.push(vec![]);
            }
            '<' if next == Some('<') => return None,
            '>' | '<' => {
                // `echo hi>out` : `>` opens a new token, unless it stands after the number fd (`2>`), `&`
                // , or `*` of the PowerShell (`*>`); with Bash `echo *>out` the `*` is an argument.
                if !word.chars().all(|d| {
                    d.is_ascii_digit() || matches!(d, '&' | '>' | '<') || (powershell && d == '*')
                }) {
                    push_word(seg, &mut word);
                }
                word.push(c);
            }
            c if c.is_whitespace() => push_word(seg, &mut word),
            c => word.push(c),
        }
    }
    if quote.is_some() {
        return None;
    }
    if let Some(seg) = segs.last_mut() {
        push_word(seg, &mut word);
    }
    finalize_compound_segments(segs, powershell)
}

fn finalize_compound_segments(segs: Vec<Vec<String>>, powershell: bool) -> Option<Vec<String>> {
    let mut out = vec![];
    for seg in segs {
        let mut kept: Vec<String> = vec![];
        let mut it = seg.into_iter();
        while let Some(tok) = it.next() {
            match redirect_token(&tok, powershell) {
                Some(true) => {
                    it.next()?;
                }
                Some(false) => {}
                None => kept.push(tok),
            }
        }
        let Some(first) = kept.first() else { continue };
        if SHELL_KEYWORDS.contains(&first.to_lowercase().as_str()) {
            return None;
        }
        out.push(kept.join(" "));
    }
    (!out.is_empty()).then_some(out)
}

/// Proposed rules for blocking once: the split order is one rule per paragraph.
/// (`cargo test 2>&1 | grep x` → `Bash(cargo test:*)`, `Bash(grep x:*)`), the matching is.
/// separated (repeated circle, `$(...)`...) is a syntax matching rule such as `suggest_rule`.
///
/// Empty when the rule still contains control characters (unseparable multi-line commands), punctuation
/// or incorrect (`check_rule` refuses): there are no rules that match this command.
/// When the user waits, the user can still Allow once, and the rest can only Refuse.
pub(crate) fn suggest_rules(tool: &str, input: &Value) -> Vec<String> {
    let rules = suggest_rules_raw(tool, input);
    if rules
        .iter()
        .any(|r| r.chars().any(char::is_control) || r.contains(',') || !well_formed_rule(r))
    {
        return vec![];
    }
    rules
}

fn suggest_rules_raw(tool: &str, input: &Value) -> Vec<String> {
    let tool = tool.trim();
    let whole = suggest_rule(tool, input);
    if !is_shell_tool(tool) {
        return vec![whole];
    }
    let cmd = str_field(input, &["command"]).trim();
    if !is_compound(cmd) {
        return vec![whole];
    }
    let Some(segs) = split_compound(cmd, tool == "PowerShell") else {
        return vec![whole];
    };
    let mut rules: Vec<String> = vec![];
    for s in &segs {
        let r = shell_rule(tool, s);
        // The rule is either too broad or too complex: stop splitting.
        if rule_too_broad(&r) || shell_inner(&r).is_some_and(is_compound) {
            return vec![whole];
        }
        if !rules.contains(&r) {
            rules.push(r);
        }
    }
    rules
}

/// The existing rule covers `rule`: perfect match, or the prefix `T(P:*)` rule with the same tool
/// The command of `rule` begins with `P` (by word).
pub(super) fn rule_covered(existing: &[String], rule: &str) -> bool {
    existing.iter().any(|e| {
        if e == rule {
            return true;
        }
        let (Some((et, ei)), Some((rt, ri))) = (e.split_once('('), rule.split_once('(')) else {
            return false;
        };
        let (Some(ei), Some(ri)) = (ei.strip_suffix(')'), ri.strip_suffix(')')) else {
            return false;
        };
        let Some(prefix) = ei.strip_suffix(":*") else {
            return false;
        };
        let ri = ri.strip_suffix(":*").unwrap_or(ri);
        et == rt
            && !prefix.trim().is_empty()
            && !prefix.contains('*')
            && (ri == prefix || ri.starts_with(&format!("{prefix} ")))
    })
}

/// Separate the `rule` column (many rules, each line one) into a list, leaving the line blank and coincident.
pub(super) fn rules_of(stored: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for r in stored.split('\n').map(str::trim).filter(|r| !r.is_empty()) {
        if !out.iter().any(|x| x == r) {
            out.push(r.to_string());
        }
    }
    out
}

/// The rule of thumb is a non-separate conjugate command: only allow once, because the next time
/// The agent switches a character and it's out of sync, and the command is hard to control.
pub(super) fn literal_compound(rule: &str) -> bool {
    shell_inner(rule).is_some_and(is_compound)
}

/// The rule is too broad: name of the scraping tool, except for the read-only tool (WebFetch, WebSearch...) and
/// the specific MCP tool; or the part in the puzzle that only has a wildcard.
/// The command (Bash, PowerShell) or file editing (Edit, Write...) allows you to do anything.
pub(super) fn rule_too_broad(rule: &str) -> bool {
    let r = rule.trim();
    match r.split_once('(') {
        None => !(is_read_only_tool(r) || is_specific_mcp_tool(r)),
        Some((name, rest)) => {
            let inner = rest.strip_suffix(')').unwrap_or(rest);
            name.trim().is_empty()
                || inner
                    .chars()
                    .all(|c| matches!(c, '*' | ':' | '/' | '\\') || c.is_whitespace())
        }
    }
}

#[cfg(test)]
pub(super) fn check_rule(rule: &str) -> Result<()> {
    check_rule_opts(rule, false)
}

pub(super) fn check_rule_opts(rule: &str, allow_comma: bool) -> Result<()> {
    if rule.is_empty() {
        bail!("Permission rule is empty");
    }
    if rule.chars().any(char::is_control) {
        bail!("Permission rules cannot contain control characters or line breaks");
    }
    if !allow_comma && rule.contains(',') {
        bail!(
            "Permission rules cannot contain commas because the Hub uses commas to separate rules"
        );
    }
    if rule.contains('(') && !rule.trim_end().ends_with(')') {
        bail!("Permission rule \"{rule}\" is missing the closing parenthesis `)`");
    }
    if !well_formed_rule(rule) {
        bail!("Invalid permission rule \"{rule}\". Use Name or Name(...) with one rule per line");
    }
    if rule_too_broad(rule) {
        bail!(
            "Permission rule \"{rule}\" is too broad. Specify a command or path, for example Bash(npx tsc:*)"
        );
    }
    Ok(())
}

/// A rule must be one `Name` or `Name(...)`. The name allows letters, numbers, `_`, `-`, and `*`, with parentheses
/// It's closed in the last letter, and the second rule doesn't apply inside. `A(x) / B(y)` excluded:
/// Claude Code sees it as a reminder rather than `--allowedTools`'s value, and a breakdown.
///
/// Do not count the odd in the command: the actual command has odd (`grep "fn foo(" x`, `case a) ...`), so
/// only detects adjacent rules matching `) [/ ,] Name(` outside quotes.
pub(crate) fn well_formed_rule(rule: &str) -> bool {
    let r = rule.trim();
    let (name, rest) = match r.find('(') {
        Some(i) => (&r[..i], Some(&r[i..])),
        None => (r, None),
    };
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '*'))
    {
        return false;
    }
    let Some(rest) = rest else { return true };
    let Some(inner) = rest.strip_prefix('(').and_then(|s| s.strip_suffix(')')) else {
        return false;
    };
    !has_glued_rule(inner)
}

/// In the second part there is `)` (without a flash) followed by a waymark, `/` or `,` and then a public name.
/// instrument (the initials or `mcp__`) and `(`: sign two rules attached to a line.
fn has_glued_rule(inner: &str) -> bool {
    let chars: Vec<char> = inner.chars().collect();
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match quote {
            Some(q) => {
                if c == '\\' && q == '"' {
                    i += 1;
                } else if c == q {
                    quote = None;
                }
            }
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == ')' => {
                let mut j = i + 1;
                while j < chars.len() && (chars[j].is_whitespace() || matches!(chars[j], '/' | ','))
                {
                    j += 1;
                }
                let start = j;
                while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                    j += 1;
                }
                let tool: String = chars[start..j].iter().collect();
                let looks_tool = tool.starts_with("mcp__")
                    || tool.chars().next().is_some_and(|c| c.is_ascii_uppercase());
                if j > i + 1 && looks_tool && chars.get(j) == Some(&'(') {
                    return true;
                }
            }
            None => {}
        }
        i += 1;
    }
    false
}

/// The flawed part of the `<tool>(...)` rule, leave the `:*` tail.
fn inner_of<'a>(rule: &'a str, prefix: &str) -> Option<&'a str> {
    let inner = rule.trim().strip_prefix(prefix)?.strip_suffix(')')?.trim();
    Some(inner.strip_suffix(":*").unwrap_or(inner).trim())
}

/// The wrong part of the `Bash(...)` rule.
fn bash_inner(rule: &str) -> Option<&str> {
    inner_of(rule, "Bash(")
}

/// The flawed part of the `Bash(...)` or `PowerShell(...)` rule: danger control command.
pub(super) fn shell_inner(rule: &str) -> Option<&str> {
    bash_inner(rule).or_else(|| inner_of(rule, "PowerShell("))
}

/// Convert a Claude-style Bash rule to an Antigravity rule (`command(<command name>)`).
///
/// Antigravity only allows by name, so only transfer the Bash rule of one
/// The single command; the other rule (Edit, Write, merge command...) returns `None`.
pub(crate) fn to_agy_rule(claude_rule: &str) -> Option<String> {
    let inner = bash_inner(claude_rule)?;
    if inner.is_empty() || scan_compound(inner, cfg!(unix)) {
        return None;
    }
    let first = inner.split_whitespace().next()?;
    if has_meta(first) {
        return None;
    }
    Some(format!("command({first})"))
}

/// Users may enter a `command(<name>)` rule directly for Antigravity.
pub(super) fn agy_native(rule: &str) -> Option<&str> {
    let name = rule
        .trim()
        .strip_prefix("command(")?
        .strip_suffix(')')?
        .trim();
    (!name.is_empty() && !name.contains(char::is_whitespace) && !has_meta(name)).then_some(name)
}

// -------------------------------------------------------------------- the warrant for the arrest of the suspect.

const DOWNLOADERS: &[&str] = &[
    "curl",
    "wget",
    "iwr",
    "irm",
    "invoke-webrequest",
    "invoke-restmethod",
    "downloadstring",
    "downloadfile",
];
const SHELL_SINKS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "ksh",
    "fish",
    "iex",
    "invoke-expression",
    "powershell",
    "pwsh",
];

fn words_of(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_'))
        .filter(|w| !w.is_empty())
}

fn has_downloader(low: &str) -> bool {
    words_of(low).any(|w| DOWNLOADERS.contains(&w))
}

/// Leave the words in front of the actual command: `sudo`, `env`, assign the `X=1` variable...
fn strip_prefix_words(mut w: Vec<&str>) -> Vec<&str> {
    while let Some(first) = w.first() {
        let skip = matches!(
            *first,
            "sudo" | "doas" | "env" | "nohup" | "time" | "command" | "exec" | "xargs"
        ) || (first.contains('=') && !first.starts_with('-'));
        if !skip {
            break;
        }
        w.remove(0);
    }
    w
}

fn segment_words(seg: &str) -> Vec<&str> {
    strip_prefix_words(
        seg.split_whitespace()
            .map(|t| t.trim_matches(['"', '\'']))
            .filter(|t| !t.is_empty())
            .collect(),
    )
}

/// `-f`, `-fd`, `-uf`: short chess clusters containing the letter `ch`.
fn short_flag_has(arg: &str, ch: char) -> bool {
    arg.starts_with('-')
        && !arg.starts_with("--")
        && arg.len() <= 5
        && arg[1..].chars().all(|c| c.is_ascii_alphabetic())
        && arg.contains(ch)
}

/// The following flags are used when deleting: `-r`, `-rf`, `--recursive`, `-Recurse`, `/s`.
fn recursive_flag(arg: &str) -> bool {
    arg == "--recursive"
        || arg == "/s"
        || (arg.starts_with('-') && arg.len() >= 2 && "-recurse".starts_with(arg))
        || short_flag_has(arg, 'r')
}

fn pipes_to_shell(low: &str) -> bool {
    let parts: Vec<&str> = low.split('|').collect();
    for i in 1..parts.len() {
        let w = segment_words(parts[i]);
        let Some(first) = w.first() else { continue };
        let name = first.rsplit(['/', '\\']).next().unwrap_or(first);
        if SHELL_SINKS.contains(&name) && parts[..i].iter().any(|p| has_downloader(p)) {
            return true;
        }
    }
    false
}

fn segment_dangerous(seg: &str) -> bool {
    let w = segment_words(seg);
    let Some(first) = w.first() else { return false };
    let cmd = first.rsplit(['/', '\\']).next().unwrap_or(first);
    let cmd = cmd.strip_suffix(".exe").unwrap_or(cmd);
    let args = &w[1..];
    match cmd {
        "rm" | "rmdir" | "rd" | "del" | "erase" | "remove-item" | "ri" => {
            args.iter().any(|a| recursive_flag(a))
        }
        "git" => {
            let mut i = 0;
            while i < args.len() {
                let a = args[i];
                if matches!(a, "-c" | "-C" | "--git-dir" | "--work-tree") {
                    i += 2;
                } else if a.starts_with('-') {
                    i += 1;
                } else {
                    break;
                }
            }
            let Some(&sub) = args.get(i) else {
                return false;
            };
            let rest = &args[i + 1..];
            match sub {
                "push" => rest.iter().any(|a| {
                    a.starts_with("--force")
                        || *a == "--mirror"
                        || short_flag_has(a, 'f')
                        || (a.starts_with('+') && a.len() > 1)
                }),
                "reset" => rest.contains(&"--hard"),
                "clean" => rest
                    .iter()
                    .any(|a| a.starts_with("--force") || short_flag_has(a, 'f')),
                _ => false,
            }
        }
        "format" | "format.com" | "format-volume" | "diskpart" => true,
        c if c.starts_with("mkfs") => true,
        "dd" => args.iter().any(|a| a.starts_with("of=/dev/")),
        _ => false,
    }
}

fn dangerous_text(text: &str) -> bool {
    let low = text.to_lowercase();
    if pipes_to_shell(&low) {
        return true;
    }
    let downloads = has_downloader(&low);
    if downloads {
        let sink = words_of(&low).any(|w| SHELL_SINKS.contains(&w));
        // `iex (iwr ...)`, `bash -c "$(curl ...)"`, `bash <(curl ...)`
        if words_of(&low).any(|w| matches!(w, "iex" | "invoke-expression"))
            || (sink && (low.contains("$(") || low.contains("<(") || low.contains('`')))
        {
            return true;
        }
    }
    low.split([';', '|', '&', '\n', '\r', '`', '(', ')', '{', '}'])
        .any(segment_dangerous)
}

/// Dangerous order: only Allow once, not "always allowed".
///
/// Get the command, or JSON parameter with `command` field.
/// never considered dangerous by this standard.
pub(crate) fn is_dangerous(tool: &str, input_or_command: &str) -> bool {
    if is_edit_tool(tool.trim()) {
        return false;
    }
    let t = input_or_command.trim();
    if t.starts_with('{')
        && let Ok(Value::Object(o)) = serde_json::from_str::<Value>(t)
        && let Some(Value::String(c)) = o.get("command")
    {
        return dangerous_text(c);
    }
    dangerous_text(t)
}
