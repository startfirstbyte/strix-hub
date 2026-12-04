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

/// So tên vai, bỏ qua hoa thường và khoảng trắng ("@ThưKý" khớp "Thư ký").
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
pub fn fts_query(q: &str) -> String {
    q.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{w}\""))
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn kind_vi(kind: &str) -> &str {
    match kind {
        "decision" => "quyết định",
        "constraint" => "ràng buộc",
        "question" => "câu hỏi",
        "fact" => "sự thật",
        other => other,
    }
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
    format!("#{} {who}{reply}: {}", m.id, m.body)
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
        assert!(same_name("ThưKý", "Thư ký"));
    }

    #[test]
    fn fts_query_is_quoted() {
        assert_eq!(
            fts_query("thanh toán OR \"x"),
            "\"thanh\" \"toán\" \"OR\" \"x\""
        );
    }
}
