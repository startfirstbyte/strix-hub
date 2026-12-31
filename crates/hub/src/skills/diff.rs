//! The changed lines an approval card shows for a skill.

/// The lines between the first and the last difference of two texts, removed lines before added
/// ones, under the number of the first one. None when both have the same lines.
pub(super) fn changed_lines(old: &[&str], new: &[&str]) -> Option<String> {
    let same_start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[same_start..], &new[same_start..]);
    let same_end = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let removed = &old[..old.len() - same_end];
    let added = &new[..new.len() - same_end];
    if removed.is_empty() && added.is_empty() {
        return None;
    }
    let mut part = format!("from line {} (- current, + new):\n", same_start + 1);
    for (sign, lines) in [('-', removed), ('+', added)] {
        for line in lines {
            part.push_str(&format!("{sign} {line}\n"));
        }
    }
    Some(part)
}
