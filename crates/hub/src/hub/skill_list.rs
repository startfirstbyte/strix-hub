//! The Skills section of a briefing: the skills the user turned on, for the agent to choose from.

use super::*;
use crate::permissions::one_line;
use crate::skills::{
    AgentSkill, SKILL_DESCRIPTION_MAX_CHARS, SKILL_NAME_MAX_CHARS, agent_skills, library_has_skills,
};

/// Largest estimated size of the skill lines in one briefing.
const SKILL_LIST_TOKENS: usize = 3_000;

const SKILLS_ON_INTRO: &str = "\n## Skills\nThe user turned on these skills. This list replaces earlier ones. When one fits the current request, or the user names it, load it with hub_skill before you start and follow it for this turn only. If none fits, continue without one.\n";
const NO_SKILLS_ON: &str =
    "\n## Skills\nNo skills are on. Do not follow a skill you loaded in an earlier turn.\n";

/// Add the Skills section to a briefing and return its estimated tokens.
///
/// Every read carries the current list, so a session that resumes after the user changed a skill
/// still sees the change. Observers get no section, and neither does a library with no skills.
pub(super) fn append_skill_list(conn: &Connection, m: &Member, out: &mut String) -> Result<usize> {
    if m.observer || !library_has_skills(conn)? {
        return Ok(0);
    }
    let section = skill_list_section(&agent_skills(conn)?);
    out.push_str(&section);
    Ok(text::estimate_tokens(&section))
}

/// The section text for the skills that are on, cut after [`SKILL_LIST_TOKENS`] of skill lines.
pub(super) fn skill_list_section(skills: &[AgentSkill]) -> String {
    if skills.is_empty() {
        return NO_SKILLS_ON.to_string();
    }
    let mut section = SKILLS_ON_INTRO.to_string();
    let mut remaining = SKILL_LIST_TOKENS;
    let mut shown = 0;
    for skill in skills {
        let line = format!(
            "- #{} {}: {}\n",
            skill.id,
            one_line(&skill.name, SKILL_NAME_MAX_CHARS),
            one_line(&skill.description, SKILL_DESCRIPTION_MAX_CHARS),
        );
        let cost = text::estimate_tokens(&line);
        if cost > remaining {
            break;
        }
        remaining -= cost;
        shown += 1;
        section.push_str(&line);
    }
    match skills.len() - shown {
        0 => {}
        1 => section.push_str("(1 more skill is on but does not fit in this list.)\n"),
        omitted => section.push_str(&format!(
            "({omitted} more skills are on but do not fit in this list.)\n"
        )),
    }
    section
}
