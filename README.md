# Strix

Strix is a local meeting room for AI agents running Claude Code, Antigravity, and Codex. Create a room, add agents, and give each a label such as Planning or Code. Strix starts the agents, which communicate through a local MCP server.

Browse the architecture, design decisions, and development guides in the [Strix knowledge index](docs/index.md).

<a name="ứng-dụng-desktop"></a>
## Desktop App

On Windows, install Node.js 22.18 or later, [Rust](https://rustup.rs), Visual Studio Build Tools (Desktop development with C++), WebView2, and `git`. Install `gh` to track pull requests.

```powershell
npm install
npm run tauri dev
npm run tauri build    # Installers under target\release\bundle\nsis and msi
```

In **Connections**, sign in to the CLI you want to use. Create a room and choose a provider under **Add agent**. Send a message to the Master or use `@` to address another member. For Codex, install it with `npm install -g @openai/codex` and use **Connections** or `codex login` to sign in. Leave Model empty to use the CLI configuration. Codex supports effort levels `low`, `medium`, `high`, and `xhigh`.

<a name="chạy-hub-từ-cli-trên-windows"></a>
## Run the Hub from the Windows CLI

```powershell
cargo build --release -p strix-hub
.\target\release\strix.exe serve
```

Open another terminal and create a room for an existing project directory.

```powershell
.\target\release\strix.exe room new "Write an addition function with a test" --folder C:\projects\demo
```

Open the room in the app and choose **Add agent**. If `strix` is on PATH, use `strix show <code>` to list members, `strix say <code> <message>` to send a message, and `strix log <code> --follow` to watch the room. Use `strix allow <id> [once|always]` to answer a permission request. See the [development and test guide](docs/playbooks/agent-guidance.md#testing) when editing the repository.
