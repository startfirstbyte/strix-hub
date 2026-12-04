# Agent Hub — Multi-Agent AI Chat Hub (local-first)

Ứng dụng chat điều phối nhiều AI agent (Claude, Gemini, Codex…) chạy local, theo Project → Task.

- Đặc tả UI/UX + DB: https://claude.ai/artifact/DpHViNDZdfy2mimK9utRQr
- Schema SQLite: `db/schema.sql` (WAL, FTS5, context snapshots)

## Stack
Tauri 2 + React/TypeScript + SQLite (rusqlite bundled, FTS5) + sidecar TypeScript điều phối agent.

## Cấu trúc
```
agent-hub/
├── docs/                    # đặc tả, ghi chú thiết kế
├── db/
│   ├── schema.sql           # DDL đầy đủ
│   └── migrations/          # migration cho refinery (V1__init.sql…)
├── src/                     # React UI
│   ├── components/
│   │   ├── navigator/       # ProjectList, TaskList, SmartViews, CommandPalette
│   │   ├── workspace/       # TaskHeader, AgentRoster, MessageItem, HandoffCard, Composer
│   │   ├── inspector/       # Context / Handoff / Run tabs
│   │   └── roles/           # Roles & Models settings
│   ├── stores/              # Zustand stores
│   └── lib/                 # client gọi Tauri invoke/Channel
├── src-tauri/src/           # Rust core: DB writer, prompt assembly, events
└── sidecar/src/adapters/    # AgentAdapter cho Anthropic, Gemini, OpenAI/Codex, CLI
```
