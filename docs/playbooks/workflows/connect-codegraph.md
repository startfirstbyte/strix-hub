---
type: Playbook
title: Connect CodeGraph in Connections
description: Index a project, add CodeGraph as a local MCP server, choose its tool rules, and fix the errors Strix shows.
tags: [mcp, codegraph, connections, troubleshooting]
status: stable
---

# Connect CodeGraph in Connections

Follow these steps to let Strix agents search a project's code with CodeGraph. CodeGraph runs on your computer as a local MCP server. Strix applies your Allow, Ask or Block choice to each call, as [MCP Tool Calls](../../domain/permissions.md#mcp-tool-calls) describes.

Claude Code and Codex turns with CodeGraph were checked on Linux. Antigravity, macOS, Windows and the desktop app were not. See [What Has Been Verified](#what-has-been-verified).

## Before You Start

- Use the Strix desktop app. A Hub started with `strix serve` cannot add or test MCP servers.
- Install CodeGraph and check that your terminal finds it:

  ```sh
  command -v codegraph
  codegraph version
  ```

  The steps here were checked with version 1.6.7. Keep the path that `command -v` prints for troubleshooting.
- Unlock your system credential store. Strix keeps the server's environment values and signing key there.

You do not need `codegraph install`. That command adds CodeGraph to the configuration of each CLI, outside Strix. A Codex writer keeps the MCP servers from its own configuration, so it can call CodeGraph there without your Strix rules. See [Permissions and Approval](../../domain/permissions.md).

## 1. Index the Project

Run these commands in each project folder that agents will search:

```sh
cd /path/to/your/project
codegraph init
codegraph status
```

`codegraph status` reports `Index is up to date` when the index is ready. The index is stored in `.codegraph/` in the project.

Strix starts the server in the room's work folder. A room with its own [Git worktree](../../domain/rooms-and-chat.md#room-worktrees) needs its own `codegraph init` in the worktree.

## 2. Add the Server

If you already have a JSON configuration with an `mcpServers` object, select **Import JSON** in **Connections → MCP servers**. Paste the configuration, select **Preview**, check the CodeGraph settings against the table below and choose **Import selected**. Existing names are skipped unless you rename or replace them. For a new server continue with step 3.

Open **Connections**, find **MCP servers**, and select **Add server**.

| Field | Value |
| --- | --- |
| **Name** | `codegraph` |
| **Command** | `codegraph` |
| **Arguments, one per line** | `serve` on the first line and `--mcp` on the second |
| **One shared copy for all projects** | Leave it off. A shared copy starts in your home folder, not in the project. |

Choose what happens to CodeGraph's background process before you save. By default, `codegraph serve --mcp` starts a daemon that serves every session on the project, and the daemon keeps running after Strix quits.

| Environment variable | After you quit Strix | Another CodeGraph session on the same project, such as your own terminal agent |
| --- | --- | --- |
| None (default) | The daemon stays running. In CodeGraph 1.6.7 it is set to exit after 5 minutes without a client. | Both sessions share the daemon. |
| `CODEGRAPH_NO_DAEMON` set to `1` | No CodeGraph process that Strix started remains. | Only one server may write the index. If the other session started first, Test in Strix fails. If Strix started first, the other session reads without auto-sync. |

To set the variable, select **Add variable**, enter `CODEGRAPH_NO_DAEMON` as the name and `1` as the value. Adding or removing a variable later resets the tool rules of step 4.

Check the command and arguments under **Strix will run**, then select **Save**. The program runs with your access, outside the provider sandbox.

## 3. Enable and Test

1. Select the project in **Test in**. The list holds projects that have an open room.
2. Turn the switch on the `codegraph` row on. Strix runs the test and opens the row. Select **Test** to run it again.

The result reads `Test connected in <project>: 1 tool listed.` The tool is `codegraph_explore`. Test lists tools and calls none.

A passing test does not show that the project has an index. Without one, the tool answers `No CodeGraph project is loaded for this session.`

## 4. Set the Tool Rule

On `codegraph_explore`, select **Allow** and tick **Read-only turns**.

| Setting | Effect |
| --- | --- |
| **Allow** | The call runs without asking you. |
| **Ask** | Every call shows a card. This is the rule until you choose one. |
| **Block** | Agents cannot list or call the tool. |
| **Read-only turns** | A turn that cannot write may use the tool. Without the mark, only turns that can write may use it. |

CodeGraph reports that this tool only reads, and Strix shows that as a suggestion. The mark is your decision.

If CodeGraph is updated and the tool's definition changes, the tool shows **Definition changed**. It goes back to **Ask** without **Read-only turns**, unless it is blocked. Choose the rule again.

## 5. Ask an Agent

Ask a question about the code in a room of the project, for example: `@Claude use the codegraph MCP server to show who calls <function>.` The agent lists the tools with `hub_mcp_tools` and calls them with `hub_mcp_call`.

### What a Card Means

A **Call MCP tool** card appears when the tool is set to **Ask**. The agent's turn waits.

- The first line names the server and tool, `codegraph: codegraph_explore`. The rest is everything the call sends.
- **Allow once** runs this one call. The next call shows a new card.
- **Deny** refuses the call. The tool does not run.
- If you do not answer within 5 minutes, the card expires and the tool does not run. Ask the agent again. An agent may also repeat the call on its own, which opens a new card.

A tool set to **Allow** shows no card.

## Troubleshooting

### Errors in Connections

The first three messages follow `Could not test:`. If the server started, select **Error output** on the failed line to read what it wrote before it stopped.

| What Strix shows | What to do |
| --- | --- |
| `MCP command not found on PATH` | Enter the full path from `command -v codegraph` as **Command**. The desktop app can have a shorter `PATH` than your terminal. |
| `MCP initialization failed` | CodeGraph exited before it answered. With `CODEGRAPH_NO_DAEMON`, this happens when a daemon from another session holds the project. Run `codegraph daemon`, pick the project and press Enter to stop it, or remove the variable and set the tool rule again. |
| `MCP startup timed out` or `MCP server exited` | The server did not start and list its tools within 60 seconds, or it stopped. Run `codegraph serve --mcp` in the project folder to see its own messages, then press Ctrl-C. |
| `Test needs a project. Open a room in a project folder first.` | Open a room in the project folder. |
| `Enable the server to test it.` | Turn the server's switch on. |
| `Needs confirmation` | The stored settings no longer match their signature. Read them, then select **Confirm**. |
| `Credential store unavailable` | Unlock the system credential store. |

### Messages an Agent Reports

| Message | Meaning |
| --- | --- |
| `No CodeGraph project is loaded for this session.` | CodeGraph found no `.codegraph/` for the room's folder. Run `codegraph init` there. |
| `This MCP server or tool is not available.` | The name is wrong, the tool is blocked, or this turn may not use it. |
| `The user blocked this MCP tool.` | The tool is set to **Block**. |
| `This turn cannot write, and the user has not marked this MCP tool as read-only.` | Tick **Read-only turns** if the agent may use it in such turns. |
| `The user denied this permission.` | You selected **Deny**. |
| `The approval expired. Request the action again if it is still needed.` | No answer within 5 minutes. |
| `This call is already waiting for approval.` | Answer the card that is open. |
| `The MCP tool, its permission or this turn's access changed. The tool did not run.` | A setting changed while the call was waiting. Ask the agent to call again. |
| `MCP call timed out` | One call ran longer than 4 minutes. |

## What Has Been Verified

Checked on 2026-12-28 on Ubuntu 26.04.1 LTS with CodeGraph 1.6.7.

### Real Provider Turns

Claude Code 2.1.358 (`haiku`) and Codex CLI 0.180.0 (`gpt-6.3-astra`, and `gpt-6-luna` with low effort) ran against a Hub of their own with a two-file project. Each case ran once.

| Case | Claude Code | Codex |
| --- | --- | --- |
| **Allow** and **Read-only**, a turn that can write and one that cannot | Both got a CodeGraph result | Both got a CodeGraph result (`gpt-6-luna`) |
| **Ask**, **Allow once** after about 270 seconds | The result arrived in the same turn and the tool ran once | The same with `gpt-6.3-astra`, and with `gpt-6-luna` after the change below |
| **Ask**, no answer | Claude called twice more, each time with a new card, then reported the expiry after about 15 minutes | Reported the expiry and did not call again |
| **Block** | Not listed, and the call was refused without reaching CodeGraph | The same (`gpt-6-luna`) |

Codex first lost such calls with `gpt-6-luna`. Codex runs MCP tools inside its `exec` tool, which hands a running call back to the model every 30 seconds. The model stopped waiting after 196 and 230 seconds, the turn ended and the card expired. Strix now asks Codex to call Strix tools directly, as [Design Decisions](../../design/decisions.md) records. With that change, `gpt-6-luna` waited 271 seconds for **Allow once** and 299 seconds for an expiry. The read-only and **Block** cases and `gpt-6.3-astra` were run before the change and not repeated.

### Background Daemon

Checked with the `codegraph` command of step 2, after one call, by ending only the Hub process:

- With the default settings, the server that the Hub started ended and the CodeGraph daemon stayed.
- With `CODEGRAPH_NO_DAEMON` set to `1`, no CodeGraph process of that run remained.

With `CODEGRAPH_NO_DAEMON` set and another daemon already running, Test failed with `MCP initialization failed`. This was checked with a script in place of the provider CLI. The 5 minute idle exit comes from CodeGraph's source and was not waited out. The case where Strix starts first was checked with two `codegraph serve` processes, without Strix.

### Not Verified

Antigravity turns, CodeGraph on macOS or Windows, a large project, the operating system's credential store during these runs, and the steps as clicked in the desktop app. The steps were read from the app's source.

The [end-to-end test](../../../crates/hub/tests/mcp.rs) covers the tool rules, cards and server cleanup with a small test server instead of CodeGraph.
