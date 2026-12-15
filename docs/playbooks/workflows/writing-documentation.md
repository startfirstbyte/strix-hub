---
type: Playbook
title: Writing documentation
description: File naming, domain structure, and plain-text readability for Strix documentation.
tags: [documentation, writing, review]
status: stable
---

# Writing Documentation

Use this playbook when adding, revising, or moving repository documentation. Follow the [knowledge index](../../index.md#maintaining-the-documentation) for metadata and sources.

## Name the File

- Name new documentation files and topic folders with short, descriptive English words in lowercase separated by hyphens. Use established domain terms so readers can predict the page's subject from its path. For example, `work-planning.md` identifies a domain and `writing-documentation.md` names a workflow.
- Use `index.md` for a folder's reading map. Follow established names that tools expect, such as `README.md` and `AGENTS.md`.

## Place the Page in the Domain Hierarchy

- Start from the [knowledge index](../../index.md). Use `docs/domain/` for business terminology and rules, `docs/architecture/` for system structure and runtime flows, `docs/design/` for decisions and proposals, `docs/playbooks/` for procedures, and `docs/archive/` for historical material.
- Extend the page that already owns the topic when the new material fits. Add a subfolder when a domain has several related pages that benefit from a shared index. Link each new page from its nearest relevant index with a label that identifies its subject.
- Keep each rule in one authoritative section. Link to that section from other pages. When moving a page, update links to it and relative links inside it.

## Write for People and Agents

- Write in English and use the same terms as the UI, API, and source. Give the page one descriptive title and open with its purpose and scope. Use headings that name the topic, prerequisites, or task a reader is looking for.
- State who acts, when a rule applies, and what result follows. Put the main rule first and its exceptions next to it. Distinguish requirements from advice and observed behavior from proposals. Define unfamiliar terms on first use and write exact command names, paths, or symbols where they help someone verify a claim.
- Prefer plain-text Markdown. Use short paragraphs and lists for rules and numbered steps for procedures. Use fenced blocks for runnable commands and examples, with their prerequisites and expected results in prose. Use simple tables for lookups and diagrams where relationships need a visual. State the essential relationships, decisions, and outcomes in prose so readers can understand them directly in the raw `.md` file.

## Verify Before Publishing

1. Start from the applicable index and follow the links to the page. Check that its file name, location, and title identify the same topic.
2. Open the raw Markdown. Check that the intended reader can find the rule, tell when it applies, and identify the expected result.
3. Check local link targets and anchors. Confirm that linked source supports the rule or example, especially after moving a page or changing a heading.

For example, place a task dependency rule in [Turn Completion and Task Results](../../domain/work-planning.md#turn-completion-and-task-results), reachable from the [domain map](../../domain/index.md). State the rule directly. If a task reports `done` during a turn, its dependent tasks wait until the Hub settles that turn. Link to the code or regression test that verifies the rule. [Task dispatch](../../../crates/hub/src/tasks/dispatch.rs).
