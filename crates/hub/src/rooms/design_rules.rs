//! Shared design kit rules (#64): the instruction text every provider receives, the class list
//! extracted from a project's kit, and the lint the Hub runs on changed artboards.
//!
//! The rule text is written once here and reused by the MCP server instructions, the built-in
//! `Design` label, the default `Designer` role, and the context pack for design members.

use std::{collections::BTreeSet, path::Path};

use crate::files::{self, KIT_DIR};

/// The design kit rule as a string literal, so `concat!` can embed it in other constants.
macro_rules! design_kit_rule {
    () => {
        "Use the shared design kit. Read .strix/canvas/_kit/Components.html first and reuse its components. Start each artboard with <meta name=\"strix:kit\" content=\"kit.css\"> so the Hub injects _kit/kit.css. Do not hard-code colors, fonts, or corner radii; use the kit's CSS variables and classes. Add a missing component to _kit/kit.css and _kit/Components.html before using it. If the project has no _kit/ yet, create both files from the colors and type in the project's own code before the first artboard."
    };
}
pub(crate) use design_kit_rule;

/// The design kit rule shared by every channel that instructs designers.
#[cfg(test)]
pub(crate) const DESIGN_KIT_RULE: &str = design_kit_rule!();

/// Kit stylesheet assumed when an artboard does not name a usable one.
pub(crate) const DEFAULT_KIT: &str = "kit.css";
/// At most this many kit classes are listed in a context pack.
const MAX_LISTED_CLASSES: usize = 300;
/// At most this many examples are quoted per lint problem.
const MAX_SAMPLES: usize = 3;

/// The kit section of a design member's context pack: the current class list. The rule itself
/// already reaches them through their label or role instructions and the MCP instructions.
pub(crate) fn briefing_section(project: &Path) -> String {
    let canvas = project.join(files::canvas_dir_name(project));
    let mut out = String::from("\n## Design kit\n");
    match files::load_kit(&canvas, DEFAULT_KIT) {
        Ok(css) => {
            let classes = kit_classes(&css);
            if classes.is_empty() {
                out.push_str("Kit classes: none yet.\n");
            } else {
                let shown: Vec<String> = classes
                    .iter()
                    .take(MAX_LISTED_CLASSES)
                    .map(|c| format!(".{c}"))
                    .collect();
                let more = classes.len().saturating_sub(MAX_LISTED_CLASSES);
                out.push_str(&format!("Kit classes: {}", shown.join(" ")));
                if more > 0 {
                    out.push_str(&format!(" (+{more} more in _kit/{DEFAULT_KIT})"));
                }
                out.push('\n');
            }
        }
        Err(files::KitError::Missing) => {
            out.push_str("This project has no _kit/kit.css yet.\n");
        }
        Err(e) => out.push_str(&format!(
            "_kit/{DEFAULT_KIT} cannot be used: {}.\n",
            e.message()
        )),
    }
    out
}

/// Class names (without the dot) used in the selectors of `css`, sorted and deduplicated.
/// Declarations, at-rule preludes, comments, and strings are ignored.
pub(crate) fn kit_classes(css: &str) -> Vec<String> {
    let mut out = BTreeSet::new();
    for (prelude, _) in css_rules(css) {
        selector_classes(&prelude, &mut out);
    }
    out.into_iter().collect()
}

/// Classes of a kit stylesheet by name, or why it cannot be injected.
pub(crate) type KitLoader<'a> = dyn Fn(&str) -> Result<BTreeSet<String>, files::KitError> + 'a;

/// Lint one artboard against the kit rules. Returns human-readable problems, empty when clean.
/// `load_kit` resolves the kit the artboard declares, exactly as serving would.
pub(crate) fn lint_artboard(html: &str, load_kit: &KitLoader) -> Vec<String> {
    let mut problems = vec![];
    let head = &html.as_bytes()[..html.len().min(16 * 1024)];
    let kit = match files::board_kit(head) {
        None => {
            problems.push("missing <meta name=\"strix:kit\" content=\"kit.css\">".to_string());
            None
        }
        Some(name) => match load_kit(&name) {
            Ok(classes) => Some(classes),
            Err(e) => {
                problems.push(format!("kit not applied: {}", e.message()));
                None
            }
        },
    };
    let kit = kit.as_ref();

    let (sheets, inline) = style_sources(html);
    let mut colors = BTreeSet::new();
    let mut fonts = false;
    let mut check = |decls: &str| {
        for decl in decls.split(';') {
            let Some((prop, value)) = decl.split_once(':') else {
                continue;
            };
            if prop.trim().eq_ignore_ascii_case("font-family") && !uses_kit_value(value) {
                fonts = true;
            }
            hard_coded_colors(value, &mut colors);
        }
    };
    let mut redeclared = BTreeSet::new();
    for css in &sheets {
        for (prelude, body) in css_rules(css) {
            check(&body);
            if let Some(kit) = kit {
                let mut used = BTreeSet::new();
                selector_classes(&prelude, &mut used);
                redeclared.extend(used.intersection(kit).cloned());
            }
        }
    }
    for decls in &inline {
        check(&strip_css_noise(decls));
    }

    if !colors.is_empty() {
        problems.push(format!("hard-coded colors ({})", samples(&colors, "")));
    }
    if fonts {
        problems.push("custom font-family".to_string());
    }
    if !redeclared.is_empty() {
        problems.push(format!(
            "redeclares kit classes ({})",
            samples(&redeclared, ".")
        ));
    }
    problems
}

/// Classes of the kit stylesheet `name` in the project's `_kit/`, validated like serving does.
pub(crate) fn project_kit_classes(
    project: &Path,
    name: &str,
) -> Result<BTreeSet<String>, files::KitError> {
    let canvas = project.join(files::canvas_dir_name(project));
    let css = files::load_kit(&canvas, name)?;
    Ok(kit_classes(&css).into_iter().collect())
}

/// A value that only refers to the kit (`var(...)`) or is a CSS-wide keyword.
fn uses_kit_value(value: &str) -> bool {
    let v = value
        .trim()
        .trim_end_matches("!important")
        .trim()
        .to_ascii_lowercase();
    v.starts_with("var(")
        || ["inherit", "initial", "unset", "revert", "revert-layer"].contains(&v.as_str())
}

/// Whether the project has a `_kit/` folder, which turns the lint on.
pub(crate) fn has_kit(project: &Path) -> bool {
    project
        .join(files::canvas_dir_name(project))
        .join(KIT_DIR)
        .is_dir()
}

fn samples(set: &BTreeSet<String>, prefix: &str) -> String {
    let mut out: Vec<String> = set
        .iter()
        .take(MAX_SAMPLES)
        .map(|s| format!("{prefix}{s}"))
        .collect();
    if set.len() > MAX_SAMPLES {
        out.push(format!("+{} more", set.len() - MAX_SAMPLES));
    }
    out.join(", ")
}

/// CSS blocks as (prelude, own declarations): style rules at any depth, including those nested
/// in `@media` or in another rule (CSS nesting), and at-rules with declarations such as
/// `@font-face`. Grouping at-rules such as `@media` are not returned themselves. A rule's own
/// declarations exclude its nested blocks. Comments and strings are removed first.
fn css_rules(css: &str) -> Vec<(String, String)> {
    struct Block {
        prelude: String,
        own: String,
        /// Length of `own` at the last `;` or nested block, so a nested prelude can be cut off.
        settled: usize,
        nested: bool,
    }
    let css = strip_css_noise(css);
    let mut rules = vec![];
    let mut stack: Vec<Block> = vec![];
    let mut boundary = 0;
    for (i, c) in css.char_indices() {
        match c {
            '{' => {
                if let Some(top) = stack.last_mut() {
                    top.nested = true;
                    top.own.truncate(top.settled);
                }
                stack.push(Block {
                    prelude: css[boundary..i].trim().to_string(),
                    own: String::new(),
                    settled: 0,
                    nested: false,
                });
                boundary = i + 1;
            }
            '}' => {
                // Grouping at-rules are returned too: with CSS nesting they can hold their own
                // declarations (`.a { @media (...) { color: red } }`).
                if let Some(b) = stack.pop() {
                    rules.push((b.prelude, b.own));
                }
                if let Some(top) = stack.last_mut() {
                    top.own.push(';');
                    top.settled = top.own.len();
                }
                boundary = i + 1;
            }
            _ => {
                if let Some(top) = stack.last_mut() {
                    top.own.push(c);
                    if c == ';' {
                        top.settled = top.own.len();
                    }
                }
                if c == ';' {
                    boundary = i + 1;
                }
            }
        }
    }
    rules
}

/// Remove `/* */` comments and the contents of quoted strings (keeping empty quotes).
fn strip_css_noise(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut chars = css.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev = '\0';
                for d in chars.by_ref() {
                    if prev == '*' && d == '/' {
                        break;
                    }
                    prev = d;
                }
            }
            '"' | '\'' => {
                out.push(c);
                let mut escaped = false;
                for d in chars.by_ref() {
                    if escaped {
                        escaped = false;
                    } else if d == '\\' {
                        escaped = true;
                    } else if d == c {
                        break;
                    }
                }
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// Add the class names in a selector list to `out`. `.5` (a number) is not a class, and
/// at-rule preludes (`@font-face`, `@page`) have no classes.
fn selector_classes(prelude: &str, out: &mut BTreeSet<String>) {
    if prelude.starts_with('@') {
        return;
    }
    let bytes = prelude.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'.' && bytes.get(i + 1).is_some_and(|&c| is_ident_start(c)) {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && is_ident_char(bytes[end]) {
                end += 1;
            }
            out.insert(prelude[start..end].to_string());
            i = end;
        } else {
            i += 1;
        }
    }
}

fn is_ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c == b'-' || c >= 0x80
}

fn is_ident_char(c: u8) -> bool {
    is_ident_start(c) || c.is_ascii_digit()
}

/// Add `#hex`, `rgb(`, `rgba(`, `hsl(`, and `hsla(` colors found in a declaration value.
fn hard_coded_colors(value: &str, out: &mut BTreeSet<String>) {
    // `url(#id)` references an SVG fragment, not a color.
    let value = &strip_urls(value);
    let lower = value.to_ascii_lowercase();
    for f in ["rgba(", "rgb(", "hsla(", "hsl("] {
        let mut from = 0;
        while let Some(i) = lower[from..].find(f) {
            let at = from + i;
            from = at + f.len();
            let before = lower[..at].chars().next_back();
            if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '-') {
                continue;
            }
            let end = lower[at..].find(')').map_or(lower.len(), |j| at + j + 1);
            // `rgb(var(--ink-rgb) / .5)` is built from kit variables.
            if lower[at..end].contains("var(") {
                continue;
            }
            out.insert(value[at..end].trim().to_string());
        }
    }
    let bytes = value.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let mut end = i + 1;
            while end < bytes.len() && bytes[end].is_ascii_hexdigit() {
                end += 1;
            }
            let len = end - i - 1;
            let word_ends = bytes.get(end).is_none_or(|c| !is_ident_char(*c));
            if matches!(len, 3 | 4 | 6 | 8) && word_ends {
                out.insert(value[i..end].to_string());
            }
            i = end.max(i + 1);
        } else {
            i += 1;
        }
    }
}

/// `value` with the contents of every `url(...)` removed.
fn strip_urls(value: &str) -> String {
    let lower = value.to_ascii_lowercase();
    let mut out = String::with_capacity(value.len());
    let mut from = 0;
    while let Some(i) = lower[from..].find("url(") {
        let open = from + i + "url(".len();
        out.push_str(&value[from..open]);
        from = lower[open..].find(')').map_or(value.len(), |j| open + j);
    }
    out.push_str(&value[from..]);
    out
}

/// CSS sources of an artboard: `<style>` element contents and inline `style` attribute values.
/// HTML comments and everything inside `<svg>` are ignored.
fn style_sources(html: &str) -> (Vec<String>, Vec<String>) {
    let text = files::strip_html_comments(html);
    let text = remove_elements(&text, "svg");
    let mut sheets = vec![];
    let mut rest = String::with_capacity(text.len());
    let lower = text.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = find_open_tag(&lower, from, "style") {
        rest.push_str(&text[from..i]);
        let Some(open_end) = lower[i..].find('>').map(|j| i + j + 1) else {
            from = text.len();
            break;
        };
        let close = lower[open_end..]
            .find("</style")
            .map_or(text.len(), |j| open_end + j);
        sheets.push(text[open_end..close].to_string());
        from = lower[close..]
            .find('>')
            .map_or(text.len(), |j| close + j + 1);
    }
    rest.push_str(&text[from.min(text.len())..]);
    (sheets, style_attributes(&rest))
}

/// `text` without `<name ...>...</name>` elements (case-insensitive). A self-closing `<name/>`
/// removes only its tag, nested elements of the same name are matched by depth, and an unclosed
/// element runs to the end.
fn remove_elements(text: &str, name: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    while let Some(i) = find_open_tag(&lower, from, name) {
        out.push_str(&text[from..i]);
        from = element_end(&lower, i, name);
    }
    out.push_str(&text[from.min(text.len())..]);
    out
}

/// Offset just after the element `<name` that opens at `start`, counting nested `<name` elements.
fn element_end(lower: &str, start: usize, name: &str) -> usize {
    let close = format!("</{name}");
    let mut depth = 0usize;
    let mut i = start;
    while i < lower.len() {
        if lower[i..].starts_with(&close) {
            let end = lower[i..].find('>').map_or(lower.len(), |k| i + k + 1);
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return end;
            }
            i = end;
        } else if find_open_tag(lower, i, name) == Some(i) {
            let Some(k) = lower[i..].find('>') else {
                return lower.len();
            };
            let end = i + k + 1;
            if !lower[..end - 1].ends_with('/') {
                depth += 1;
            } else if depth == 0 {
                return end;
            }
            i = end;
        } else {
            i += lower[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    lower.len()
}

/// Offset of the next `<name` opening tag in lowercase `lower` at or after `from`.
fn find_open_tag(lower: &str, from: usize, name: &str) -> Option<usize> {
    let pat = format!("<{name}");
    let mut at = from;
    while let Some(i) = lower.get(at..)?.find(&pat) {
        let start = at + i;
        let next = lower.as_bytes().get(start + pat.len());
        if next.is_none_or(|c| *c == b'>' || *c == b'/' || c.is_ascii_whitespace()) {
            return Some(start);
        }
        at = start + pat.len();
    }
    None
}

/// Values of `style="..."` attributes in `html`.
fn style_attributes(html: &str) -> Vec<String> {
    let lower = html.to_ascii_lowercase();
    let mut out = vec![];
    let mut from = 0;
    while let Some(i) = lower[from..].find("style") {
        let at = from + i;
        from = at + "style".len();
        let before = lower[..at].chars().next_back();
        if !before.is_some_and(char::is_whitespace) {
            continue;
        }
        let after = lower[from..].trim_start();
        let Some(value) = after.strip_prefix('=') else {
            continue;
        };
        let value = value.trim_start();
        let offset = lower.len() - value.len();
        let Some(q) = value.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            continue;
        };
        if let Some(end) = value[1..].find(q) {
            out.push(html[offset + 1..offset + 1 + end].to_string());
            from = offset + 1 + end;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn extracts_kit_classes_from_selectors_only() {
        let css = r#"
            /* .commented {} */
            @font-face { font-family: "Be Vietnam Pro"; src: url("data:font/woff2;base64,AA.bb") }
            :root { --ink: #111; --w: 1.5rem }
            .btn, .btn.primary:hover > .icon { color: var(--ink) }
            @media (min-width: 40.5em) { .chip-sm { padding: 2px } }
            @keyframes pulse { 50.5% { opacity: .5 } }
            .card::before { content: ".fake" }
            .x_1 {}
        "#;
        assert_eq!(
            kit_classes(css),
            ["btn", "card", "chip-sm", "icon", "primary", "x_1"]
        );
    }

    #[test]
    fn clean_artboard_has_no_problems() {
        let html = r##"<head><meta name="strix:kit" content="kit.css"><style>
            .layout { display: grid; gap: var(--space-2); color: var(--ink) }
            #main { padding: 8px }
        </style></head><body><div class="btn" style="margin: 4px">#123 is an issue</div>
        <svg><path fill="#ff0000" style="stroke: rgb(0,0,0)"/></svg></body>""##;
        assert_eq!(
            lint_artboard(html, &|_| Ok(set(&["btn"]))),
            Vec::<String>::new()
        );
    }

    #[test]
    fn reports_missing_kit_meta() {
        assert_eq!(
            lint_artboard("<p>x</p>", &|_| Ok(set(&[]))),
            ["missing <meta name=\"strix:kit\" content=\"kit.css\">"]
        );
    }

    #[test]
    fn reports_hard_coded_colors_in_styles_and_attributes() {
        let html = r##"<meta name="strix:kit" content="kit.css"><style>
            .a { color: #FFF; background: rgba(0, 0, 0, .5) }
            .b { border-color: hsl(10 20% 30%); box-shadow: 0 0 0 1px #12345678 }
        </style><div style="color:#abcdef">x</div><div style='background: #zzz'>y</div>"##;
        assert_eq!(
            lint_artboard(html, &|_| Ok(set(&[]))),
            ["hard-coded colors (#12345678, #FFF, #abcdef, +2 more)"]
        );
    }

    #[test]
    fn reports_custom_fonts_and_redeclared_kit_classes() {
        let html = r#"<meta name="strix:kit" content="kit.css"><style>
            @font-face { font-family: "Mine"; src: url(mine.woff2) }
            .btn { padding: 0 }
            .mine .chip { margin: 0 }
        </style>"#;
        assert_eq!(
            lint_artboard(html, &|_| Ok(set(&["btn", "chip", "card"]))),
            ["custom font-family", "redeclares kit classes (.btn, .chip)"]
        );
    }

    #[test]
    fn ignores_comments_and_svg() {
        let html = r#"<meta name="strix:kit" content="kit.css"><!-- <style>.a{color:#fff}</style> -->
            <SVG viewBox="0 0 1 1"><style>.s { fill: #000; font-family: x }</style></SVG>"#;
        assert!(lint_artboard(html, &|_| Ok(set(&[]))).is_empty());
    }

    #[test]
    fn accepts_kit_variables_and_svg_references() {
        let html = r##"<meta name="strix:kit" content="kit.css"><style>
            .a { font-family: var(--font-sans); background: rgb(var(--ink-rgb) / .5) }
            .b { font-family: inherit !important; filter: url(#fade); mask: url("#cafe") }
        </style>"##;
        assert!(lint_artboard(html, &|_| Ok(set(&[]))).is_empty());
    }

    #[test]
    fn svg_removal_handles_self_closing_and_nested_elements() {
        let load = |_: &str| Ok(set(&[]));
        let html = r#"<meta name="strix:kit" content="kit.css"><svg/><p style="color:#abc">x</p>"#;
        assert_eq!(lint_artboard(html, &load), ["hard-coded colors (#abc)"]);
        let nested = r#"<meta name="strix:kit" content="kit.css">
            <svg><svg><path style="fill:#111"/></svg><path style="fill:#222"/></svg>
            <p style="color:#333">x</p>"#;
        assert_eq!(lint_artboard(nested, &load), ["hard-coded colors (#333)"]);
    }

    #[test]
    fn ignores_comments_in_inline_styles() {
        let html = r#"<meta name="strix:kit" content="kit.css"><p style="/*color:#abc*/ color:var(--ink)">x</p>"#;
        assert!(lint_artboard(html, &|_| Ok(set(&[]))).is_empty());
    }

    #[test]
    fn handles_nested_css_rules() {
        let html = r#"<meta name="strix:kit" content="kit.css"><style>
            .a { @media (width > 1px) { color: #abc; & b { display: block } } }
        </style>"#;
        assert_eq!(
            lint_artboard(html, &|_| Ok(set(&[]))),
            ["hard-coded colors (#abc)"]
        );
        assert_eq!(
            kit_classes(".btn { color: var(--ink); &:hover { opacity: .8 } .icon { x: y } }"),
            ["btn", "icon"]
        );
        let html = r##"<meta name="strix:kit" content="kit.css"><style>
            .card { color: #123456; &:hover { color: var(--x) } }
        </style>"##;
        assert_eq!(
            lint_artboard(html, &|_| Ok(set(&[]))),
            ["hard-coded colors (#123456)"]
        );
    }

    #[test]
    fn lints_against_the_declared_kit() {
        let html = r#"<meta name="strix:kit" content="theme.css"><style>.btn { x: y }</style>"#;
        let load = |name: &str| match name {
            "theme.css" => Ok(set(&["btn"])),
            _ => Err(files::KitError::Missing),
        };
        assert_eq!(
            lint_artboard(html, &load),
            ["redeclares kit classes (.btn)"]
        );
        let missing = r#"<meta name="strix:kit" content="missing.css">"#;
        assert_eq!(
            lint_artboard(missing, &load),
            ["kit not applied: the kit file in _kit/ does not exist"]
        );
    }

    #[test]
    fn briefing_lists_kit_classes() {
        let dir = tempfile::tempdir().unwrap();
        let section = briefing_section(dir.path());
        assert!(
            !section.contains(DESIGN_KIT_RULE),
            "the rule comes from instructions"
        );
        assert!(section.contains("no _kit/kit.css yet"), "{section}");

        let kit = dir.path().join(".strix/canvas/_kit");
        std::fs::create_dir_all(&kit).unwrap();
        std::fs::write(kit.join("kit.css"), ".btn{} .chip{}").unwrap();
        let section = briefing_section(dir.path());
        assert!(section.contains("Kit classes: .btn .chip\n"), "{section}");
        assert!(has_kit(dir.path()));
        assert_eq!(
            project_kit_classes(dir.path(), "kit.css"),
            Ok(set(&["btn", "chip"]))
        );
    }
}
