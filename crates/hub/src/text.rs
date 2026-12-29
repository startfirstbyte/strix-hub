//! Estimate tokens, parse mentions, build FTS queries, and format messages for agents.

use crate::hub::{MessageKind, MessageView};

const ASCII_CHARS_PER_TOKEN: usize = 4;
/// What agents call the person using Strix.
pub(crate) const USER_LABEL: &str = "User";

/// Roughly four ASCII characters or one non-ASCII character per token.
/// This errs high for Vietnamese and CJK text.
pub(crate) fn estimate_tokens(s: &str) -> usize {
    let mut ascii: usize = 0;
    let mut non_ascii = 0;
    for ch in s.chars() {
        if ch.is_ascii() {
            ascii += 1;
        } else {
            non_ascii += 1;
        }
    }
    ascii.div_ceil(ASCII_CHARS_PER_TOKEN) + non_ascii
}

/// Whether a character would be invisible or would change how text the user approves reads: a
/// control character other than tab, line feed and carriage return, a zero-width character, a byte
/// order mark, or a bidirectional control. An approval card must show exactly what runs.
pub(crate) fn is_hidden_character(c: char) -> bool {
    matches!(
        c,
        '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{061C}'
            | '\u{FEFF}'
    ) || (c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
}

/// The longest prefix of `s` that fits in `max_tokens` under [`estimate_tokens`].
pub(crate) fn take_tokens(s: &str, max_tokens: usize) -> &str {
    let mut remaining = max_tokens.saturating_mul(ASCII_CHARS_PER_TOKEN);
    for (index, ch) in s.char_indices() {
        let cost = if ch.is_ascii() {
            1
        } else {
            ASCII_CHARS_PER_TOKEN
        };
        if cost > remaining {
            return &s[..index];
        }
        remaining -= cost;
    }
    s
}

/// Take the names after `@`, for example "@Coder does next" → ["Coder"].
pub(crate) fn mentions(s: &str) -> Vec<String> {
    let mut out = vec![];
    for (i, c) in s.char_indices() {
        if c != '@' {
            continue;
        }
        let prev_ok = i == 0
            || !s[..i]
                .chars()
                .next_back()
                .is_some_and(|p| p.is_alphanumeric());
        if !prev_ok {
            continue;
        }
        let name: String = s[i + 1..]
            .chars()
            .take_while(|ch| ch.is_alphanumeric() || *ch == '_' || *ch == '-')
            .collect();
        let tail = &s[i + 1 + name.len()..];
        if tail.starts_with(['/', '\\'])
            || tail
                .strip_prefix('.')
                .is_some_and(|rest| rest.starts_with(char::is_alphanumeric))
        {
            continue;
        }
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// Compare member or label names, ignoring case and white space ("@Test" to "Test").
pub fn same_name(mention: &str, name: &str) -> bool {
    let norm = |x: &str| {
        x.chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    norm(mention) == norm(name)
}

/// Turn the user phrase into a safe FTS5 query: each word into a cluster in a binary.
/// FTS5 removes accents but treats `đ` and `d` as distinct, so a term starting with either matches both.
pub(crate) fn fts_query(q: &str) -> String {
    q.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| {
            let lower = w.to_lowercase();
            match lower.strip_prefix(['d', 'đ']) {
                Some(rest) => format!("(\"d{rest}\" OR \"đ{rest}\")"),
                None => format!("\"{w}\""),
            }
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

/// How agents see the sender of `m`: its label, `Hub` for an event, or `User`.
pub(crate) fn sender_label(m: &MessageView) -> &str {
    match (m.from_agent, m.kind) {
        (true, _) => &m.from,
        (false, MessageKind::Event) => "Hub",
        (false, MessageKind::Chat | MessageKind::Handoff) => USER_LABEL,
    }
}

/// A short line for agent: `#12 Claude: DONE 1` or `#13 Hub: ...`.
pub(crate) fn format_message(m: &MessageView) -> String {
    let who = sender_label(m);
    let reply = m
        .reply_to
        .map(|r| format!(" (reply to #{r})"))
        .unwrap_or_default();
    // A `hub_attach` message (`FILE <path>` for an agent attachment) already includes the path in its
    // unless the path is switched to the reader in another folder.
    // No one sends, even if they type a message that starts with "FILE".
    let from_hub_attach = m.body.starts_with("FILE ")
        && m.attachments
            .iter()
            .all(|a| a.from.is_some() && m.body.contains(&a.path));
    let files = if !m.attachments.is_empty() && !from_hub_attach {
        let paths: Vec<&str> = m.attachments.iter().map(|a| a.path.as_str()).collect();
        if m.body.trim().is_empty() {
            format!("[Attachments: {}]", paths.join(", "))
        } else {
            format!(" [Attachments: {}]", paths.join(", "))
        }
    } else {
        String::new()
    };
    format!("#{} {who}{reply}: {}{files}", m.id, m.body)
}

/// The name of the room is taken from the task: the first line, maximum 8 words and 48 characters.
pub(crate) fn title_from_goal(goal: &str) -> String {
    let line = goal
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let mut out = String::new();
    for (i, w) in line.split_whitespace().enumerate() {
        if i == 8 || out.chars().count() + w.chars().count() + 1 > 48 {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    let out = out.trim_end_matches([',', '.', ':', ';']).to_string();
    let mut chars = out.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => out,
    }
}

/// PR is mentioned in the messages: link `github.com/<owner>/<repo>/pull/<n>`
/// or `PR #<n>`, `PR#<n>`.
pub(crate) fn pr_refs(body: &str) -> Vec<(Option<String>, i64)> {
    let mut out: Vec<(Option<String>, i64)> = vec![];
    let mut push = |r: (Option<String>, i64)| {
        if r.1 > 0 && !out.contains(&r) {
            out.push(r);
        }
    };
    let mut rest = body;
    while let Some(i) = rest.find("github.com/") {
        rest = &rest[i + "github.com/".len()..];
        let seg: Vec<&str> = rest
            .split(|c: char| c.is_whitespace() || matches!(c, ')' | '>' | ']' | '"' | '\''))
            .next()
            .unwrap_or("")
            .split('/')
            .collect();
        if seg.len() >= 4 && seg[2] == "pull" {
            let digits: String = seg[3].chars().take_while(char::is_ascii_digit).collect();
            if let Ok(n) = digits.parse() {
                push((Some(format!("{}/{}", seg[0], seg[1])), n));
            }
        }
    }
    let lower = body.to_lowercase();
    let mut pos = 0;
    while let Some(i) = lower[pos..].find("pr") {
        let start = pos + i;
        pos = start + 2;
        let before_ok = start == 0
            || !lower[..start]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric);
        let after = lower[pos..].trim_start_matches(' ');
        if before_ok && let Some(num) = after.strip_prefix('#') {
            let digits: String = num.chars().take_while(char::is_ascii_digit).collect();
            if let Ok(n) = digits.parse() {
                push((None, n));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimates_tokens_by_character_class() {
        for (input, expected) in [
            ("", 0),
            ("abcd", 1),
            ("abcde", 2),
            ("Tôi muốn bạn thiết kế chi tiết", 12),
            ("日本語の文章".repeat(5).as_str(), 30),
            ("🎉", 1),
            ("ab日cd🎉e", 4),
        ] {
            assert_eq!(estimate_tokens(input), expected, "{input:?}");
        }
    }

    #[test]
    fn takes_tokens_at_character_boundaries() {
        assert_eq!(take_tokens("a日", 0), "");
        assert_eq!(take_tokens("a日", 1), "a");
        assert_eq!(take_tokens("日🎉", 1), "日");
        assert_eq!(take_tokens("abcd日", 1), "abcd");
        assert_eq!(take_tokens("a日", 2), "a日");
        assert_eq!(take_tokens("a日", usize::MAX), "a日");
    }

    #[test]
    fn take_tokens_returns_the_longest_prefix_that_fits() {
        let alphabet = ['a', 'ế', '日', '🎉'];
        for length in 0..=4 {
            for mut index in 0..alphabet.len().pow(length) {
                let mut input = String::new();
                for _ in 0..length {
                    input.push(alphabet[index % alphabet.len()]);
                    index /= alphabet.len();
                }
                for budget in 0..=5 {
                    let prefix = take_tokens(&input, budget);
                    assert!(input.starts_with(prefix), "{input:?}, {prefix:?}");
                    assert!(estimate_tokens(prefix) <= budget, "{prefix:?}, {budget}");
                    if let Some(next) = input[prefix.len()..].chars().next() {
                        let longer = &input[..prefix.len() + next.len_utf8()];
                        assert!(estimate_tokens(longer) > budget, "{longer:?}, {budget}");
                    }
                }
            }
        }
    }

    #[test]
    fn mentions_are_found() {
        assert_eq!(
            mentions("@Coder implement, @Reviewer review. Email a@b.c"),
            vec!["Coder", "Reviewer"]
        );
        assert!(same_name("KiểmThử", "Kiểm thử"));
    }

    #[test]
    fn titles_come_from_goal() {
        assert_eq!(
            title_from_goal("add Apple Pay checkout and regression tests for refunds and wallets"),
            "Add Apple Pay checkout and regression tests for"
        );
        assert_eq!(
            title_from_goal("  \n fix the video upload."),
            "Fix the video upload"
        );
    }

    #[test]
    fn fts_query_is_quoted() {
        assert_eq!(
            fts_query("thanh toán OR \"x"),
            "\"thanh\" AND \"toán\" AND \"OR\" AND \"x\""
        );
        assert_eq!(
            fts_query("Đăng ký dang"),
            "(\"dăng\" OR \"đăng\") AND \"ký\" AND (\"dang\" OR \"đang\")"
        );
    }

    #[test]
    fn finds_pr_references() {
        let refs = pr_refs("DONE PR #12 https://github.com/a/b/pull/14, see pr#12 and SPR #9");
        assert_eq!(refs, vec![(Some("a/b".to_string()), 14), (None, 12)]);
        assert!(pr_refs("No PR here #5").is_empty());
    }

    #[test]
    fn formats_user_attachments_for_agents() {
        let att = crate::files::AttachmentView {
            id: 1,
            message_id: Some(7),
            from: None,
            path: ".strix/files/shot.png".into(),
            name: "shot.png".into(),
            mime: "image/png".into(),
            bytes: 123,
            note: None,
            created_at: 0,
            sha256: "abc".into(),
            linked: false,
        };
        let with_text = MessageView {
            id: 7,
            kind: crate::hub::MessageKind::Chat,
            from: "You".into(),
            from_agent: false,
            body: "See the image".into(),
            reply_to: None,
            created_at: 0,
            attachments: vec![att.clone()],
            task_id: None,
            skills: vec![],
        };
        assert_eq!(
            format_message(&with_text),
            "#7 User: See the image [Attachments: .strix/files/shot.png]"
        );
        let only_file = MessageView {
            body: String::new(),
            attachments: vec![att.clone()],
            ..with_text.clone()
        };
        assert_eq!(
            format_message(&only_file),
            "#7 User: [Attachments: .strix/files/shot.png]"
        );
        // The user typing "FILE ..." must still have a path; the message of hub_attach is not repeated.
        let typed = MessageView {
            body: "FILE is broken".into(),
            ..with_text.clone()
        };
        assert_eq!(
            format_message(&typed),
            "#7 User: FILE is broken [Attachments: .strix/files/shot.png]"
        );
        let from_agent = MessageView {
            from: "Claude".into(),
            from_agent: true,
            body: "FILE .strix/files/shot.png".into(),
            attachments: vec![crate::files::AttachmentView {
                from: Some("Claude 1".into()),
                ..att
            }],
            ..with_text
        };
        assert_eq!(
            format_message(&from_agent),
            "#7 Claude: FILE .strix/files/shot.png"
        );
    }
}
