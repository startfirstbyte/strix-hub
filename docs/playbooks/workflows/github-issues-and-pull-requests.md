---
type: Playbook
title: GitHub issues and pull requests
description: How to write and create issues and pull requests that are easy to review.
tags: [development, github, review]
status: stable
---

# GitHub Issues and Pull Requests

Write issue and pull request bodies in English. Use a specific title that names the behavior or change. Put the outcome first and keep details in the section where a reviewer will look for them.

Before running `gh` commands in this repository, switch to the `startfirstbyte` profile as described in [Switch to the `startfirstbyte` Git and GitHub Profile](git-and-github-profile.md).

## Create an Issue

1. Check for an existing issue or open PR that already tracks the work. Decide whether the new issue belongs to an open Epic, then title it as described in [Group Issues into Epics](#group-issues-into-epics).
2. On GitHub, choose **Issues → New issue → Engineering issue** for a bug, feature, or refactor. Use the [Release form](../../../.github/ISSUE_TEMPLATE/release.yml) for release requests.
3. Describe the current situation, who it affects, and the desired result in **Summary**. Use **Scope** to identify what the work covers and what is outside it.
4. For a bug, add the version or commit, relevant environment, steps, and observed result in **Reproduction**. In **Acceptance Criteria**, describe what someone should be able to observe when the work is complete.
5. Use **Follow-ups and Open Issues** for dependencies, decisions, or work to track separately. Link an existing issue when available. Preview the body before submitting. Refer to code by function or module name, not by line number, because lines drift. If a line is needed, name the commit it applies to.

For CLI use, copy the body of the [engineering template](../../../.github/ISSUE_TEMPLATE/engineering.md) into a temporary Markdown file, leaving out the template's YAML frontmatter. Fill in the relevant rows and remove unused placeholders.

~~~sh
gh issue create --repo startfirstbyte/strix-hub --title "Make Lobby Master reassignment easier to follow" --body-file issue-body.md
~~~

### Group Issues into Epics

The title alone must show which Epic an issue belongs to. Start the title of an Epic and of each of its sub-issues with the same Epic name in square brackets.

| Issue | Title format | Example |
| --- | --- | --- |
| Epic | `[Name] Epic: Outcome` | `[MCP Local] Epic: Connect local MCP servers in Strix and share them with every provider` |
| Sub-issue | `[Name] Behavior or change` | `[MCP Local] Store MCP server definitions and secrets` |
| Standalone issue | `Behavior or change` | `Add a user-managed Skills library to Strix` |

- Create an Epic when at least three issues serve one outcome. For two related issues, link them to each other and keep them standalone.
- Choose an Epic name of one or two words that no other Epic uses, including closed ones. Use square brackets at the start of a title only for an Epic name.
- Leave sequence numbers such as `3/8` out of titles, because they change when a sub-issue is added or removed. State the order and dependencies in the issue bodies.
- Add the `Epic` label to the Epic. Attach each sub-issue to it with GitHub's sub-issue relationship, because the title prefix does not track progress. [GitHub sub-issues](https://docs.github.com/en/issues/tracking-your-work-with-issues/using-issues/adding-sub-issues).
- When an issue joins, leaves, or moves between Epics, update its title and its sub-issue relationship together.

To attach an issue from the CLI, pass its database ID, not its issue number. This example attaches #17 to Epic #15.

~~~sh
id="$(gh api repos/startfirstbyte/strix-hub/issues/17 --jq .id)"
gh api -X POST repos/startfirstbyte/strix-hub/issues/15/sub_issues -F sub_issue_id="$id"
~~~

## Create a Pull Request

1. Check the target branch and the diff that reviewers will see. On GitHub, start a new pull request with the intended base and compare branches. Fill in the [PR template](../../../.github/pull_request_template.md).
2. In **Summary**, state the result and why the change was needed. Use a closing reference such as `Closes #123` when the PR fulfills the issue and targets the default branch (`main`). Use `Related to #123` for partial work or a PR into an intermediate branch. [GitHub issue linking](https://docs.github.com/en/issues/tracking-your-work-with-issues/using-issues/linking-a-pull-request-to-an-issue).
3. In **Scope**, group changes by affected area. Point the reviewer to the important decision, behavior, or diff. Put screenshots, migration details, or rollout steps near the change they explain.
4. In **Verification**, record the command or manual steps, the observed result, and links to evidence when available. Use `Passed`, `Failed`, or `Not run`. For a failure or skipped check, explain the gap and its effect on review.
5. In **Follow-ups and Open Issues**, state the impact, whether the item blocks merge, and the next step. Identify unfinished commitments separately from new findings outside the agreed scope. Link follow-up issues when they exist. Use a draft when feedback would help while a merge blocker is still open.
6. Preview the body, then choose **Create pull request** or **Create draft pull request**.

For CLI use, fill in a temporary Markdown body file and use `--body-file` to preserve the formatting. The example assumes the compare branch is already pushed to the repository.

~~~sh
gh pr create --repo startfirstbyte/strix-hub --base main --head refactor/lobby-master-selection --title "Clarify how the Lobby selects a replacement Master" --body-file pr-body.md
~~~

## Format for Review

- Prefer tables for scope, verification, and open work. Use one row per meaningful change or result. A single sentence works for an empty section, such as `None` when there are no open items.
- Use a short Mermaid flowchart or sequence diagram when it helps explain a dependency, a cross-component path, or a state transition. Name the actual components and label branches or before-and-after behavior. Keep the acceptance criteria and outcomes readable in the surrounding Markdown. [GitHub Mermaid support](https://docs.github.com/en/get-started/writing-on-github/working-with-advanced-formatting/creating-diagrams).
- Replace placeholder rows before submitting. Preview links, tables, and diagrams in GitHub when using the web editor.

## Example Issue and PR

This example uses the Lobby's Master selection flow. The issue number and follow-up are illustrative.

### Example Issue

**Title** — Make Lobby Master reassignment easier to follow

#### Summary

The Lobby transfers the Master role when the current Master provider is disabled. The maintainer should be able to see how the replacement is chosen directly from the state update.

#### Scope

| Area | In scope | Out of scope |
| --- | --- | --- |
| Lobby provider controls | Clarify the Master reassignment in `toggleProvider` | Changes to provider order or room creation |

#### Acceptance Criteria

| Scenario | Expected Result |
| --- | --- |
| Disable Master with two other enabled providers | The first remaining enabled provider becomes Master |
| Disable a regular provider | The current Master stays selected |
| Disable the last enabled provider | The Lobby clears Master and disables **Open room** |

#### Follow-ups and Open Issues

None.

### Example Pull Request

**Title** — Clarify how the Lobby selects a replacement Master

#### Summary

`Closes #123`

The Lobby state update names the replacement Master and keeps selection in the existing provider order. Disabling the Master selects the first remaining enabled provider, if one exists. Disabling a different provider keeps the current Master.

~~~mermaid
flowchart LR
    Toggle["Disable a provider in Lobby"] --> Master{"Was the provider Master?"}
    Master -- Yes --> Replacement["Choose the first remaining enabled provider, if any"]
    Master -- No --> Keep["Keep the current Master"]
~~~

#### Scope

| Area | Change | Reviewer Focus |
| --- | --- | --- |
| Lobby provider controls | Name the replacement Master in [Lobby](../../../src/components/workspace/Lobby.tsx) | Check the first-enabled selection and the empty-list case |

#### Verification

| Check | Result | Evidence |
| --- | --- | --- |
| `npm test` | Passed | 13 tests passed |
| Lobby in headless Chrome with mocked Tauri | Passed | Verified reassignment, the last-provider case, and the room creation payload |
| Desktop app with real provider CLIs | Not run | The browser scenario used mocked Tauri calls |

#### Follow-ups and Open Issues

| Item | Impact | Blocks Merge? | Next Step |
| --- | --- | --- | --- |
| Follow-up finding — the Lobby browser scenario is outside the regular test suite | Routine test runs have no direct Lobby coverage | No | Track browser regression coverage in a separate issue |

For a partial PR that still needs to handle the last-provider case, use `Related to #123` and record the missing acceptance criterion as a merge blocker. For example, `Disabling the last provider still leaves Open room enabled` gives the reviewer the exact behavior to recheck after the fix.
