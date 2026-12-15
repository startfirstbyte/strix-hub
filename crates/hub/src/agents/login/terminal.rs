/// The result is `AnsiStripper::push`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Stripped {
    /// The text has the control code.
    pub(crate) text: String,
    /// The URI (empty) of the OSC 8 links is complete during this push.
    pub(crate) links: Vec<String>,
    /// The terminal receives a pointer location query (CSI 6n).
    pub(crate) cursor_position_requested: bool,
}

/// The ANSI (CSI, OSC, ESC...) and standardize down the line, keeping the state between times
/// `push` so that the escape chain is cut to pieces and still handled properly.
#[derive(Debug, Default)]
pub(crate) struct AnsiStripper {
    /// The escape chain curves at the end of the previous push (starting with ESC).
    pending: String,
    /// Just met `\r`: drop `\n` immediately after to `\r\n` only one down the line.
    skip_lf: bool,
}

/// Forcibly abandoning a chain of escapes never ends.
pub(super) const MAX_PENDING_ESCAPE: usize = 16 * 1024;

impl AnsiStripper {
    pub(crate) fn push(&mut self, s: &str) -> Stripped {
        let mut input = std::mem::take(&mut self.pending);
        input.push_str(s);
        let raw = input.as_str();
        let bytes = raw.as_bytes();
        let mut out = Stripped::default();
        let mut i = 0;

        while i < bytes.len() {
            if bytes[i] == 0x1b {
                match parse_escape(raw, i) {
                    Escape::Incomplete => {
                        if bytes.len() - i > MAX_PENDING_ESCAPE {
                            i = bytes.len();
                        } else {
                            self.pending = raw[i..].to_string();
                            return out;
                        }
                    }
                    Escape::Done { end, link } => {
                        let seq = &raw[i..end];
                        out.cursor_position_requested |= seq == "\x1b[6n";
                        // ConPTY uses CSI n C to move the cursor right. Preserve that spacing
                        // so the output does not join adjacent words.
                        if let Some(n) = cursor_forward_cols(seq) {
                            out.text.extend(std::iter::repeat_n(' ', n));
                            self.skip_lf = false;
                        }
                        if let Some(l) = link {
                            out.links.push(l);
                        }
                        i = end;
                    }
                }
                continue;
            }

            let Some(ch) = raw[i..].chars().next() else {
                break;
            };
            i += ch.len_utf8();
            match ch {
                '\r' => {
                    out.text.push('\n');
                    self.skip_lf = true;
                    continue;
                }
                '\n' => {
                    if !self.skip_lf {
                        out.text.push('\n');
                    }
                }
                '\t' => out.text.push(ch),
                c if c.is_control() => {}
                c => out.text.push(c),
            }
            self.skip_lf = false;
        }
        out
    }
}

/// The number of columns of the right pointer shift command (`ESC [ n C`, default 1), limited to the string
/// Strange escape doesn't give you too many clues. `None` If it wasn't for this order.
pub(super) fn cursor_forward_cols(seq: &str) -> Option<usize> {
    let params = seq.strip_prefix("\x1b[")?.strip_suffix('C')?;
    if params.is_empty() {
        return Some(1);
    }
    if !params.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(params.parse::<usize>().unwrap_or(1).clamp(1, 256))
}

pub(super) enum Escape {
    /// Not enough data: wait for the next push.
    Incomplete,
    /// Complete escape ends at `end`; `link` is URI OSC 8 if any.
    Done { end: usize, link: Option<String> },
}

/// Analysis of an escape chain that begins at `start` (`raw[start] == ESC`).
pub(super) fn parse_escape(raw: &str, start: usize) -> Escape {
    let bytes = raw.as_bytes();
    let Some(&kind) = bytes.get(start + 1) else {
        return Escape::Incomplete;
    };
    let body = start + 2;
    match kind {
        // CSI: ESC [ ... <final byte 0x40..=0x7E>
        b'[' => match bytes[body..].iter().position(|b| (0x40..=0x7E).contains(b)) {
            Some(p) => Escape::Done {
                end: body + p + 1,
                link: None,
            },
            None => Escape::Incomplete,
        },
        // OSC: ESC] ... (BEL or ST is ESC \)
        b']' => {
            let mut j = body;
            while j < bytes.len() {
                if bytes[j] == 0x07 {
                    return osc_done(&raw[body..j], j + 1);
                }
                if bytes[j] == 0x1b && j + 1 < bytes.len() && bytes[j + 1] == b'\\' {
                    return osc_done(&raw[body..j], j + 2);
                }
                j += 1;
            }
            Escape::Incomplete
        }
        // DCS / SOS / PM / APC: ending with ST (ESC \)
        b'P' | b'X' | b'^' | b'_' => {
            let mut j = body;
            while j < bytes.len() {
                if bytes[j] == 0x1b && j + 1 < bytes.len() && bytes[j + 1] == b'\\' {
                    return Escape::Done {
                        end: j + 2,
                        link: None,
                    };
                }
                j += 1;
            }
            Escape::Incomplete
        }
        // Select the character tables and similar: ESC (B... (3 bytes).
        b'(' | b')' | b'*' | b'+' | b'#' => {
            if body < bytes.len() {
                // The third byte is usually ASCII; otherwise just drop the first ESC + byte.
                let end = if bytes[body] < 0x80 { body + 1 } else { body };
                Escape::Done { end, link: None }
            } else {
                Escape::Incomplete
            }
        }
        // Auto is not ASCII: just remove the ESC so as not to cut between the UTF-8 characters.
        b if b >= 0x80 => Escape::Done {
            end: start + 1,
            link: None,
        },
        // Another two-byte ESC chain.
        _ => Escape::Done {
            end: body,
            link: None,
        },
    }
}

/// OSC `content` content; if it is OSC 8 (`8;params;URI`) take the URI without empty.
pub(super) fn osc_done(content: &str, end: usize) -> Escape {
    let link = content
        .strip_prefix("8;")
        .and_then(|rest| rest.split_once(';'))
        .map(|(_, uri)| uri.trim())
        .filter(|uri| !uri.is_empty())
        .map(str::to_string);
    Escape::Done { end, link }
}

/// Remove the ANSI control code (CSI, OSC, ESC) and standardize it downstream.
#[cfg(test)]
pub(crate) fn strip_ansi(raw: &str) -> String {
    AnsiStripper::default().push(raw).text
}
