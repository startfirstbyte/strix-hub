---
okf_version: "0.2"
---

# Strix Knowledge Index

Choose a folder by the question you need to answer. Each folder index links to its references, decisions, or procedures.

## Folders

- How does a room, task, turn, or permission behave? Start with the [domain map](domain/index.md).
- Where is the code, protocol, or data model? Start with the [architecture index](architecture/index.md).
- Why was a behavior chosen, and what is its implementation status? See the [design index](design/index.md).
- What rules apply to editing, reviewing, or testing the repository? See the [playbooks index](playbooks/index.md).
- Where can I find an earlier design or session record? See the [archive index](archive/index.md).

## Quick Links

- [Find a source file or directory](architecture/technical-spec.md#2-repository-map).
- [Shared agent guide](playbooks/agent-guidance.md) and startup context for [Codex](../AGENTS.md), [Claude Code](../CLAUDE.md), and [Gemini/Antigravity](../GEMINI.md).

<a name="duy-trì-tài-liệu"></a>
## Maintaining the Documentation

Use [Writing Documentation](playbooks/workflows/writing-documentation.md) to name, organize, and review documentation pages.

Use `Reference` for reference material, `Design` for proposals and decisions, and `Playbook` for procedures in YAML frontmatter. Use `status` to mark current, draft, or historical material.

Footnotes in the form `[^id]` point to `sources[].id`. For Git sources pinned to a commit, use `git show <commit>:<path>` from the checkout.

Update sources when content changes and record significant changes in the [log](log.md).

- Add `generated` when the producer and time are known.
- Add `verified` when an independent check has taken place.
- Add `stale_after` when a review date is known.

See the [OKF v0.2 specification](https://github.com/GoogleCloudPlatform/knowledge-catalog/blob/main/okf/SPEC.md) for metadata syntax.
