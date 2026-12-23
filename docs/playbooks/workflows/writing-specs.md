---
type: Playbook
title: Writing specs
description: How to specify a change to states, locks, or handoffs before implementing it.
tags: [spec, design, tasks, scheduler, permissions]
status: stable
---

# Writing Specs

Use this playbook to specify a change before implementing it. A spec is ready when an implementer has no behavior left to guess.

## When to Write a Spec

Write one when a plan or new task changes any of these:

- a stored status or its transitions
- a lock or turn admission rule
- task assignment or handoff
- permissions
- retry and recovery

No spec is needed for changes to text or layout only, or for a fix that makes code follow a rule it already should.

Get the user's approval of the spec before you edit source code. Name the spec file in every task brief for the change.

## Start the Spec

Create `docs/design/<topic>-proposal.md` with `type: Design` and `status: draft`, and link it from the [design index](../../design/index.md). The [Parallel Provider Execution Proposal](../../design/parallel-provider-execution-proposal.md) is an earlier example of the shape.

To have an agent draft it, send this prompt.

```text
Write a spec for the change below. Do not edit source code.
Follow docs/playbooks/workflows/writing-specs.md.
Fill every section from the current source. Then ask me all open questions at once and wait.

> <the change you want, in your own words>
```

## Steps

1. **State the request.** Quote the user's words. List goals and non-goals.
2. **Record current rules.** Read the source, not memory or older documents. Give each rule a link to the symbol that enforces it, and name the commit you read. Mark behavior that was derived from code but not run as **Unverified**.
3. **List every writer.** Search for each place that writes the affected state, including SQL text. [`tasks.status`](../../../crates/hub/src/tasks/status.rs) has one writer module. Do not assume another state does.
4. **State the change.** Name each current rule that changes or disappears.
5. **Find hidden assumptions.** For each changed rule, ask what else works only because it holds. Check prompts and event messages as well as code. For example, a reassigned task can tell the new member to [review `git diff`](../../../crates/hub/src/tasks/dispatch.rs), which only helps if both members see the same working tree.
6. **Fill the case table.** Check every [event](#events-to-check) against every state. A result is an outcome, "rejected" with its error, "cannot happen" with the reason, or an open question. Leave no case out.
7. **Write invariants.** Number each sentence that must always hold. Each one must be possible to break in a test. "The lock works" cannot be tested. "At most one write turn runs per working tree" can.
8. **Resolve open questions.** Ask them all at once. Give each a recommendation and what depends on it. The person who requested the change decides.
9. **Attack the spec.** Have a reviewer who did not write it look for an event order that breaks an invariant. A second provider or a fresh session works. Ask the user before starting one. Add each one found to the case table.
10. **Plan the tests.** Give every invariant and every changed case a test name. Then implement.

## Events to Check

Cross out an event only with a reason.

| Source | Events |
| --- | --- |
| Turn | Ends with success, failure, stop, or timeout. Finishes late, after its task or member has changed. |
| User | Sends a message during a turn. Resume, Restart, Retry, Mark done, Cancel. |
| Member | Added, removed, labels changed. |
| Provider | Usage limit reached, with or without a reset time. Permission request answered, denied, or expired. |
| Hub | Restarts in the middle of a turn. No free turn slot. Low memory. |
| Room | Deleted or closed during a turn. Another room writes in the same working tree. |

## When to Model Concurrency

A case table covers one event at a time. When two or more actors can change the same state at the same time, also check event orders:

- Before implementation, a model in [Quint](https://github.com/quint-co/quint) can search the design for an order that breaks an invariant.
- During implementation, [`proptest-state-machine`](https://crates.io/crates/proptest-state-machine) can run random event sequences against the Hub and compare them with a small reference model.

Neither tool is set up in this repository. Adding one is a separate decision. Until then, write the risky orders as ordinary tests.

## Template

```markdown
# <Change> Proposal

Facts come from `<branch>` at `<commit>`.

## Request
> <the user's words>

## Goals and Non-Goals
| Goal | Non-goal |
| --- | --- |

## Current Rules
| ID | Rule | Source | Verified |
| --- | --- | --- | --- |
| C1 | | | yes / Unverified |

## Changes
| Rule | Becomes | Depends on the old rule |
| --- | --- | --- |
| C1 | | |

## Cases
| ID | Event | State before | Result | Test |
| --- | --- | --- | --- | --- |
| K1 | | | | |

## Invariants
| ID | Invariant | Test |
| --- | --- | --- |
| I1 | | |

## Open Questions
| Question | Recommendation | Decides | Answer |
| --- | --- | --- | --- |
```

## Ready to Implement

- [ ] Each current rule links to source or is marked **Unverified**.
- [ ] Every writer of the affected state is listed.
- [ ] Every event is covered or crossed out with a reason.
- [ ] No open question affects a case or an invariant.
- [ ] Every invariant and changed case names a test.
- [ ] Schema changes and existing data have a migration plan.
- [ ] A reviewer who did not write the spec has tried to break it.

## After Implementation

Move the shipped rules to the [domain page](../../domain/index.md) that owns them and record the decision in [Design Decisions](../../design/decisions.md). If the code had to differ from the spec, fix the spec first and say why. Then follow [Writing Documentation](writing-documentation.md).
