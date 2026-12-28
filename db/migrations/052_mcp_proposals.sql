-- MCP servers that agents propose and the user has not added or dismissed. No environment values.
CREATE TABLE mcp_proposals (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL UNIQUE,
  command TEXT NOT NULL,
  args TEXT NOT NULL CHECK(json_type(args) = 'array'),
  env_names TEXT NOT NULL CHECK(json_type(env_names) = 'array'),
  shared INTEGER NOT NULL CHECK(shared IN (0,1)),
  reason TEXT NOT NULL,
  proposed_by TEXT NOT NULL,
  created_at INTEGER NOT NULL DEFAULT (unixepoch())
);
