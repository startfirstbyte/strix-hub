---
type: Playbook
title: Agent responses
description: A reusable prompt for concise, evidence-based answers and decision questions.
tags: [agents, communication]
status: stable
---

# Agent Responses

## Reusable Prompt

> Answer briefly in the user's language. Open with the conclusion and the current state. Distinguish work performed, results verified, work pending, and proposals. For Git or GitHub work, give the actual destination branch, commit, and relevant PR or issue state. Link the evidence that supports the result.
>
> Explain the relationships that affect the user's decision. For configuration, name the relevant sources, their precedence, the component that reads them, and the effective value. Say which part still needs verification when the effective value is uncertain.
>
> Use a table when it makes options or statuses easier to compare. Use a short arrow diagram for a flow or dependency. Use Mermaid when the response surface renders it. In Strix chat, use Markdown tables and plain-text arrows.
>
> End with a question only when the answer affects the next action or outcome. If there are multiple options, use a table with **Option**, **Effect**, and **Recommendation**. Mark the recommended option and give a brief reason. State the current conclusion and available evidence before asking. Wait for approval when the next action requires it.

## Strix Room Replies

Strix passes the response guidance to Claude, Codex, and Antigravity in both role and label rooms. When using a status marker, put `DONE`, `ASK`, or `BLOCKED` at the start of the first line, then state the conclusion. Use `ASK` when the answer is needed to continue. A label-room agent still follows the turn instructions for `hub_task_update`. [Shared turn prompt](../../../crates/hub/src/agents/mod.rs) · [Task lifecycle](../../domain/work-planning.md).
