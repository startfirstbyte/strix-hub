---
type: Design
title: Skill Management Proposal
description: Proposed skill management for Claude Code and Antigravity.
tags: [design, skills, agents]
status: draft
---

# Skill Management Proposal

This draft proposes letting users add, enable, and disable skills for **Claude Code** and **Antigravity (agy)** from Strix.

## 1. Provider Behavior Observed Locally

| | Claude Code | Antigravity |
|---|---|---|
| User skills | `~/.claude/skills/<name>/SKILL.md` | `~/.gemini/config/skills/<name>/SKILL.md` |
| Format | A directory with `SKILL.md`, `name` and `description` frontmatter, and optional `references/` | Same format |
| Built-in skills | Plugins | `~/.gemini/antigravity-cli/builtin/skills`, which Strix reads only |

Both providers share a format, so one source can be installed to both directories without converting content.

## 2. Model

- **Strix library.** `<STRIX_HOME>/skills/<name>/SKILL.md` is the source for a Strix-managed skill.
- **Installation.** Enabling a skill for one provider copies it into that provider's skills directory. The two switches on each row are independent.
- **Copies and ownership.** Copy the directory to avoid the Windows privilege requirement for symlinks. Put `.strix-managed.json` in the destination with `{source, hash, installed_at}` so Strix can identify its own installs, detect external edits, and remove the copy safely.
- **Name conflicts.** Protect every directory without `.strix-managed.json` from replacement or deletion. A user can install the Strix copy under a new name or skip it. Replacing an externally edited Strix-managed copy requires confirmation.
- **Existing local skills.** Unmanaged skills in `~/.claude/skills` and `~/.gemini/config/skills` appear under **On this machine**. **Import into Strix** copies a skill into the library and preserves the original.

## 3. Sources and Validation

1. A directory containing `SKILL.md`.
2. A `.zip` or `.skill` file.
3. A GitHub repository URL or subdirectory URL. Use `STRIX_GIT` to clone it shallowly into a temporary directory.
4. A new skill created from a form with a name, description, and body.

Validate every source before adding it to the library.

- Require `SKILL.md` with a kebab-case `name` of at most 64 characters and a nonempty `description` of at most 1,024 characters.
- Reject paths and symlinks that escape the source directory, including unsafe archive entries. Set limits such as 5 MB and 500 files.
- List executable files such as `.sh`, `.ps1`, and `.py` before enabling a skill. Treat imported content as untrusted and show script warnings in the preview.

## 4. Proposed API

Add the endpoints under `/api` in `crates/hub/src/api.rs`, with implementation in `skills.rs`.

```text
GET    /api/skills                     -> [{name, description, source, hash, has_scripts, installs:{claude:state, agy:state}}]
GET    /api/skills/local               -> unmanaged local skills available for import
POST   /api/skills                     {kind: "dir"|"zip"|"git"|"new", ...} -> validate and add to the library
POST   /api/skills/preview             {kind, ...} -> parsed content and warnings
PUT    /api/skills/{name}/install      {provider: "claude"|"agy", on: bool, force?: bool}
DELETE /api/skills/{name}              -> remove managed copies and the library entry
POST   /api/skills/{name}/update       -> reinstall the library copy for enabled providers
```

Provider states are `off | on | outdated | modified | conflict | provider_missing`. The preview operation performs no writes. `force` confirms replacement of a managed copy that was edited externally. A destination without a manifest still returns `conflict`. Tauri adds a dialog for selecting directories and archives. The webview continues to call `api(...)` through `src/lib/api.ts`.

## 5. Implementation Design

- Add `crates/hub/src/skills.rs` with `list`, `validate`, `add`, `install(provider,on)`, `remove`, and `scan_local`. Resolve provider paths from `dirs::home_dir()` as in `ensure_agy_config`. Support `STRIX_CLAUDE_SKILLS_DIR` and `STRIX_AGY_SKILLS_DIR` overrides so tests can use temporary directories.
- Copy into `<destination>.tmp-<rand>` and rename it to complete the write atomically. Clean up the temporary directory on failure.
- Keep skill content in directories. If history needs a `skills(name, source, added_at)` table, update the schema and migration and bump `SCHEMA_VERSION`.
- Allow installation when `find_cli` cannot find the provider CLI and report `provider_missing`.
- Strix agents load a new skill on their next turn because Strix starts a process per turn. A session opened outside Strix may need to reopen. Explain this in the UI.
- In phase two, expose `skills[]` on roles and list the relevant skills in the context pack on join or wake.
- Restrict skill names to `[a-z0-9-]`. Verify destination containment, reject imported symlinks, and allow only `https://` GitHub URLs.
- Tests in `crates/hub/tests/skills.rs` should cover validation, unsafe archive paths, installation and removal for both providers with temp directories, unmanaged directories, `modified` and `outdated` states, and name conflicts.

## 6. Desktop UI

Place **Skills** in the navigator alongside Roles and Connections. Follow the existing Morning/Night Mist styling and English UI labels.

1. **Skills list.** Add search, `Library | On this machine` tabs, a name and short description per row, a source chip, a `scripts` badge, independent `Claude` and `Antigravity` switches with status, and the `…` menu with View, Update, and Remove. Use **Add skill** as the primary action and explain the empty state.
2. **Add skill dialog or drawer.** Choose a source, then show **Preview** with parsed frontmatter, file tree, script and size warnings, and validation results. Let the user select providers, with both selected by default, then add the skill.
3. **Skill details.** Show rendered `SKILL.md`, the file tree, install paths, state history, and Update and Remove actions in the right inspector.
4. **Conflict or external edit.** Show a short diff with Keep both (rename) and Skip. Show Replace only for externally edited copies managed by Strix.
5. **Narrow and theme variants.** Include a 420px list layout with canvas open alongside it, and Dark and Light themes.
6. **Logic artboard.** Show `Source → Validate → Strix library → (copy) → ~/.claude/skills + ~/.gemini/config/skills`, the state table, and the API in section 4.

## 7. Phases

1. Add `skills.rs`, API, and tests. Build the list and **Add** flows for directories, archives, and new skills.
2. Add GitHub import, import of existing local skills, and update or outdated states.
3. Assign skills by role or room.
