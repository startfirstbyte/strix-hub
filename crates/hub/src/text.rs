//! Xử lý chữ: ước lượng token, tách @vai, câu truy vấn FTS, định dạng tin cho agent.

use crate::hub::MessageView;

/// Ước lượng thô: tiếng Việt có dấu tốn token hơn tiếng Anh, nên lấy 3 ký tự một token.
pub fn estimate_tokens(s: &str) -> usize {
    s.chars().count().div_ceil(3)
}

/// Lấy các tên sau `@`, ví dụ "@Coder làm tiếp" → ["Coder"].
pub fn mentions(s: &str) -> Vec<String> {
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
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// So tên vai, bỏ qua hoa thường và khoảng trắng ("@KiểmThử" khớp "Kiểm thử").
pub fn same_name(mention: &str, role: &str) -> bool {
    let norm = |x: &str| {
        x.chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    norm(mention) == norm(role)
}

/// Biến câu người dùng gõ thành truy vấn FTS5 an toàn: mỗi từ thành một cụm trong ngoặc kép.
/// FTS5 bỏ dấu nhưng không coi `đ` là `d`, nên từ bắt đầu bằng một trong hai thì tìm cả hai.
pub fn fts_query(q: &str) -> String {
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

/// Một dòng gọn cho agent: `#12 Coder: DONE 1` hoặc `#13 Hub: ...`.
pub fn format_message(m: &MessageView) -> String {
    let who = match (&m.role, m.kind.as_str()) {
        (Some(role), _) => role.clone(),
        (None, "event") => "Hub".to_string(),
        (None, _) => "Người dùng".to_string(),
    };
    let reply = m
        .reply_to
        .map(|r| format!(" (trả lời #{r})"))
        .unwrap_or_default();
    // Tin của `hub_attach` (`FILE <đường dẫn>`, file do agent gửi) đã có đường dẫn trong nội
    // dung, trừ khi đường dẫn được đổi cho người đọc ở thư mục khác. File người dùng tải lên
    // không có người gửi, kể cả khi họ gõ tin bắt đầu bằng "FILE ".
    let from_hub_attach = m.body.starts_with("FILE ")
        && m.attachments.iter().all(|a| a.from.is_some() && m.body.contains(&a.path));
    let files = if !m.attachments.is_empty() && !from_hub_attach {
        let paths: Vec<&str> = m.attachments.iter().map(|a| a.path.as_str()).collect();
        if m.body.trim().is_empty() {
            format!("[Đính kèm: {}]", paths.join(", "))
        } else {
            format!(" [Đính kèm: {}]", paths.join(", "))
        }
    } else {
        String::new()
    };
    format!("#{} {who}{reply}: {}{files}", m.id, m.body)
}

/// Tên phòng lấy từ việc cần làm: dòng đầu, tối đa 8 từ và 48 ký tự.
pub fn title_from_goal(goal: &str) -> String {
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

/// PR được nhắc trong tin: link `github.com/<owner>/<repo>/pull/<n>` (kèm repo)
/// hoặc `PR #<n>`, `PR#<n>` (repo của phòng). Không trùng lặp.
pub fn pr_refs(body: &str) -> Vec<(Option<String>, i64)> {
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
    fn mentions_are_found() {
        assert_eq!(
            mentions("@Coder làm, @Reviewer xem. email a@b.c"),
            vec!["Coder", "Reviewer"]
        );
        assert!(same_name("KiểmThử", "Kiểm thử"));
    }

    #[test]
    fn titles_come_from_goal() {
        assert_eq!(
            title_from_goal("thêm thanh toán Apple Pay, có test hồi quy cho luồng hoàn tiền và ví"),
            "Thêm thanh toán Apple Pay, có test hồi"
        );
        assert_eq!(
            title_from_goal("  \n sửa lỗi tải video."),
            "Sửa lỗi tải video"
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
        let refs = pr_refs("DONE PR #12 https://github.com/a/b/pull/14, xem pr#12 và SPR #9");
        assert_eq!(refs, vec![(Some("a/b".to_string()), 14), (None, 12)]);
        assert!(pr_refs("không có gì #5").is_empty());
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
        };
        let with_text = MessageView {
            id: 7,
            kind: "chat".into(),
            from: "Bạn".into(),
            role: None,
            body: "Xem ảnh".into(),
            reply_to: None,
            created_at: 0,
            attachments: vec![att.clone()],
            task_id: None,
        };
        assert_eq!(
            format_message(&with_text),
            "#7 Người dùng: Xem ảnh [Đính kèm: .strix/files/shot.png]"
        );
        let only_file = MessageView {
            body: String::new(),
            attachments: vec![att.clone()],
            ..with_text.clone()
        };
        assert_eq!(
            format_message(&only_file),
            "#7 Người dùng: [Đính kèm: .strix/files/shot.png]"
        );
        // Người dùng gõ "FILE ..." vẫn phải có đường dẫn; tin của hub_attach thì không lặp lại.
        let typed = MessageView {
            body: "FILE này lỗi".into(),
            ..with_text.clone()
        };
        assert_eq!(
            format_message(&typed),
            "#7 Người dùng: FILE này lỗi [Đính kèm: .strix/files/shot.png]"
        );
        let from_agent = MessageView {
            role: Some("Coder".into()),
            body: "FILE .strix/files/shot.png".into(),
            attachments: vec![crate::files::AttachmentView {
                from: Some("Claude 1".into()),
                ..att
            }],
            ..with_text
        };
        assert_eq!(format_message(&from_agent), "#7 Coder: FILE .strix/files/shot.png");
    }
}
