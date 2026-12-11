# Architecture

The [Strix Technical Specification](technical-spec.md) describes the desktop app and Hub at the reviewed source revision. Start with the section that answers your question.

- How do the desktop app, CLI, and agents reach the Hub? [Overview](technical-spec.md#1-overview).
- Which source files own the behavior? [Repository map](technical-spec.md#2-repository-map).
- How does the Hub persist and migrate data? [Data](technical-spec.md#3-data).
- How do clients call the Hub? [MCP protocol](technical-spec.md#4-mcp-protocol-mcp) · [HTTP API](technical-spec.md#5-http-api-api).
- Where do provider commands, sign-in, and output parsing live? [CLI adapters](technical-spec.md#6-agents-launched-by-strix-agents).
- Where are screens and desktop checks documented? [Frontend](technical-spec.md#11-frontend-src) · [Build, run, and test](technical-spec.md#12-build-run-and-test).
