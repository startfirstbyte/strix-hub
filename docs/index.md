---
okf_version: "0.2"
---

# Strix Knowledge Index

## Folders

- [`domain/`](domain/index.md) covers domain terminology, rules, and source entry points.
- [`architecture/`](architecture/index.md) covers the Rust architecture, shared layers, protocols, and source map.
- [`design/`](design/index.md) covers design decisions and proposals.
- [`playbooks/`](playbooks/index.md) covers development and operating procedures.
- [`archive/`](archive/index.md) preserves historical designs and implementation snapshots.

## Quick Links

- [Find a source file or directory](architecture/technical-spec.md#2-repository-map).
- [Shared agent guide](playbooks/agent-guidance.md) and startup context for [Codex](../AGENTS.md), [Claude Code](../CLAUDE.md), and [Gemini/Antigravity](../GEMINI.md).

<a name="duy-trì-tài-liệu"></a>
## Maintaining the Documentation

The bundle uses three YAML frontmatter types. Use `Reference` for reference material, `Design` for proposals and decisions, and `Playbook` for procedures. The `status` field marks current, draft, and historical material.

Footnotes in the form `[^id]` point to `sources[].id`. For Git sources pinned to a commit, use `git show <commit>:<path>` from the checkout.

Link to the authoritative section when it already covers a fact. Update sources when content changes and record significant changes in the [log](log.md). Add `generated` when the producer and time are known, `verified` when an independent check has taken place, and `stale_after` when a review date is known. See the [OKF v0.2 specification](https://github.com/GoogleCloudPlatform/knowledge-catalog/blob/main/okf/SPEC.md) for syntax.
