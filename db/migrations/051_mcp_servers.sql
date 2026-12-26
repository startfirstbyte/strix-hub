CREATE TABLE mcp_servers (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL UNIQUE,
  command TEXT NOT NULL,
  args TEXT NOT NULL CHECK(json_type(args) = 'array'),
  env_names TEXT NOT NULL CHECK(json_type(env_names) = 'array'),
  shared INTEGER NOT NULL CHECK(shared IN (0,1)),
  secret_rev TEXT NOT NULL UNIQUE,
  enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
  revision INTEGER NOT NULL CHECK(revision > 0),
  tools TEXT CHECK(json_type(tools) = 'array'),
  mac BLOB NOT NULL
);
CREATE TABLE mcp_tool_policies (
  server_id INTEGER NOT NULL REFERENCES mcp_servers(id) ON DELETE CASCADE,
  tool TEXT NOT NULL,
  policy TEXT NOT NULL CHECK(policy IN ('allow','ask','block')),
  read_only INTEGER NOT NULL CHECK(read_only IN (0,1)),
  fingerprint TEXT NOT NULL,
  PRIMARY KEY(server_id, tool)
);
CREATE TABLE mcp_secret_garbage (
  entry TEXT PRIMARY KEY NOT NULL
);
