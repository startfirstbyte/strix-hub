PRAGMA journal_mode = WAL;
PRAGMA synchronous  = NORMAL;
PRAGMA foreign_keys = ON;
PRAGMA busy_timeout = 5000;

-- Each project corresponds to a local folder
CREATE TABLE projects (
  id          INTEGER PRIMARY KEY,
  name        TEXT NOT NULL,
  folder      TEXT NOT NULL UNIQUE,         -- C:\Users\...\api-server
  created_at  INTEGER NOT NULL DEFAULT (unixepoch())
);

CREATE TABLE rooms (
  id          INTEGER PRIMARY KEY,
  code        TEXT NOT NULL UNIQUE,         -- Code at the end of the /r/<code> link
  project_id  INTEGER REFERENCES projects(id) ON DELETE SET NULL,
  name        TEXT NOT NULL,
  goal        TEXT NOT NULL DEFAULT '',
  mode        TEXT NOT NULL DEFAULT 'review' CHECK (mode IN ('review','auto')),
  status      TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open','closed')),
  pinned      INTEGER NOT NULL DEFAULT 0,
  last_opened_at INTEGER,                   -- Used by the Recent section
  turn_limit_per_hour INTEGER NOT NULL DEFAULT 30, -- The Hub pauses and asks the user when this limit is exceeded
  master_member_id INTEGER,
  created_at  INTEGER NOT NULL DEFAULT (unixepoch()),
  -- NULL keeps a room's legacy settings. Full access is never stored.
  permission_mode TEXT CHECK (permission_mode IN ('auto')),
  -- The next three are NULL for a room without a Git worktree.
  folder      TEXT,                         -- The room's work folder, in place of the project folder
  worktree    TEXT,                         -- Root of the room's worktree
  worktree_start TEXT                       -- Commit the worktree branch started from
);
CREATE INDEX idx_rooms_recent ON rooms(last_opened_at DESC);
CREATE INDEX idx_rooms_project ON rooms(project_id, status);

-- Each member represents an agent session in a room
CREATE TABLE members (
  id          INTEGER PRIMARY KEY,
  room_id     INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  app         TEXT NOT NULL,                -- claude_code, antigravity, or gemini_cli. Legacy secretary members were removed.
  label       TEXT NOT NULL,                -- 'Claude Code 2'
  model       TEXT,                         -- Model reported by the agent
  folder      TEXT,                         -- Working directory of the session
  session_key TEXT NOT NULL,                -- Identifies a returning member by app, folder, and session
  launched_by_hub INTEGER NOT NULL DEFAULT 0,
  cli_session_id TEXT,                      -- CLI session ID for resume, for example claude -p --resume
  pid         INTEGER,                      -- Process run by the Hub for the current turn, if any
  status      TEXT NOT NULL DEFAULT 'waiting_role'
              CHECK (status IN ('waiting_role','waiting','working','offline','removed')),
  last_seen_at INTEGER,
  read_upto_msg_id INTEGER,                 -- Last message read by the member
  summary_seen_version INTEGER NOT NULL DEFAULT 0, -- -1 = send the full context bundle on the next read
  session_tokens INTEGER NOT NULL DEFAULT 0, -- Estimated usage. Start a new session when the threshold is exceeded.
  session_context_window INTEGER,            -- Measured context window for the session
  wake_after  INTEGER,                      -- Wait until this time to wake the agent and batch pending messages
  git_branch  TEXT,                         -- Git branch in the session worktree, detected by the Hub
  effort      TEXT,                         -- Effort selected when Strix launched the agent
  wake_error  TEXT,                         -- Most recent turn failure for a Strix-launched agent. NULL if the latest turn succeeded.
  exhausted_until INTEGER,                  -- Usage limit without a reset time: not Master before this
  quota_until INTEGER,                      -- Provider-reported reset in Unix seconds
  UNIQUE (room_id, session_key)
);
CREATE INDEX idx_members_room ON members(room_id, status);
CREATE INDEX idx_members_quota ON members(quota_until) WHERE quota_until IS NOT NULL;

CREATE TABLE messages (
  id          INTEGER PRIMARY KEY,
  room_id     INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  member_id   INTEGER REFERENCES members(id),  -- NULL = user or system
  kind        TEXT NOT NULL DEFAULT 'chat'
              CHECK (kind IN ('chat','event','handoff')),
  reply_to_id INTEGER REFERENCES messages(id),
  body        TEXT NOT NULL,
  tokens      INTEGER,                      -- Estimated tokens. Reject messages over 1,500 tokens.
  task_id     INTEGER REFERENCES tasks(id) ON DELETE SET NULL,
  created_at  INTEGER NOT NULL DEFAULT (unixepoch()),
  -- A reply from a read-only answer run. It is not a turn's reply: it neither covers a request
  -- nor counts toward the hourly message limit.
  from_answer_run INTEGER NOT NULL DEFAULT 0 CHECK (from_answer_run IN (0, 1))
);
CREATE INDEX idx_messages_room ON messages(room_id, id);
CREATE INDEX idx_messages_reply_to ON messages(reply_to_id);
CREATE INDEX idx_messages_member_created ON messages(member_id, created_at);

-- Inbox entries record which messages are pending delivery to which members
CREATE TABLE inbox (
  member_id   INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  message_id  INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  wake        INTEGER NOT NULL DEFAULT 1,   -- 0 = silent, 1 = wake, 2 = deferred Plan task, 3 = deferred Plan chat
  delivered_at INTEGER,
  turn_read_mark INTEGER,                  -- Message high-water mark when an active turn read this request
  PRIMARY KEY (member_id, message_id)
);
CREATE INDEX idx_inbox_pending ON inbox(member_id) WHERE delivered_at IS NULL;
CREATE INDEX idx_inbox_turn_read ON inbox(member_id) WHERE turn_read_mark IS NOT NULL;
CREATE INDEX idx_inbox_message ON inbox(message_id);

-- Work labels for provider-based task assignment
CREATE TABLE labels (
  id          INTEGER PRIMARY KEY,
  name        TEXT NOT NULL UNIQUE COLLATE NOCASE,
  builtin     INTEGER NOT NULL DEFAULT 0,
  writes_code INTEGER NOT NULL DEFAULT 0,   -- Enabled only for the Code label
  instructions TEXT NOT NULL DEFAULT '',    -- Empty for custom labels
  created_at  INTEGER NOT NULL DEFAULT (unixepoch())
);

CREATE TABLE member_labels (
  member_id   INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  label_id    INTEGER NOT NULL REFERENCES labels(id),
  PRIMARY KEY (member_id, label_id)
);

CREATE TABLE plans (
  id          INTEGER PRIMARY KEY,
  room_id     INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  message_id  INTEGER,                      -- Master message immediately above the task block. NULL uses created_at.
  reported_at INTEGER,                      -- Time the Master was asked to summarize
  created_at  INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX idx_plans_room ON plans(room_id, id);

CREATE TABLE tasks (
  id          INTEGER PRIMARY KEY,
  plan_id     INTEGER NOT NULL REFERENCES plans(id) ON DELETE CASCADE,
  member_id   INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  label_id    INTEGER NOT NULL REFERENCES labels(id),
  title       TEXT NOT NULL,
  brief       TEXT NOT NULL DEFAULT '',
  provider_pinned INTEGER NOT NULL DEFAULT 1 CHECK (provider_pinned IN (0, 1)),
  status      TEXT NOT NULL DEFAULT 'todo'
              CHECK (status IN ('todo','queued','running','done','blocked','failed','cancelled')),
  waiting_on  TEXT CHECK (waiting_on IN ('user','provider')),
  note        TEXT,                         -- Short result, blocking reason, or error
  run_seconds INTEGER NOT NULL DEFAULT 0,
  tool_count  INTEGER NOT NULL DEFAULT 0,
  steps_json  TEXT NOT NULL DEFAULT '[]',
  tools_json  TEXT NOT NULL DEFAULT '[]',   -- Up to the 20 most recent tools
  created_at  INTEGER NOT NULL DEFAULT (unixepoch()),
  finished_at INTEGER,
  step_id TEXT,
  result_msg_id INTEGER REFERENCES messages(id) ON DELETE SET NULL, -- Final reply from the turn that completed the task
  turn_failures INTEGER NOT NULL DEFAULT 0,  -- Failed turns in a row. Automatic retries stop at three
  handed_off_from INTEGER REFERENCES members(id) ON DELETE SET NULL -- Member that ran the task and left the room
);
CREATE INDEX idx_tasks_plan ON tasks(plan_id, id);
CREATE INDEX idx_tasks_member ON tasks(member_id, status);
CREATE INDEX idx_tasks_result_msg ON tasks(result_msg_id);

CREATE TABLE plan_harness (
  plan_id         INTEGER PRIMARY KEY REFERENCES plans(id) ON DELETE CASCADE,
  profile_id      TEXT NOT NULL,
  profile_version INTEGER NOT NULL,
  profile_json     TEXT NOT NULL
);

CREATE TABLE plan_gate_versions (
  plan_id INTEGER NOT NULL REFERENCES plan_harness(plan_id) ON DELETE CASCADE,
  gate_id TEXT NOT NULL,
  version INTEGER NOT NULL,
  PRIMARY KEY (plan_id, gate_id)
);

CREATE TABLE harness_completions (
  task_id       INTEGER PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
  note          TEXT,
  result_msg_id INTEGER REFERENCES messages(id) ON DELETE SET NULL
);
CREATE INDEX idx_harness_completions_result_msg ON harness_completions(result_msg_id);

CREATE TABLE task_gate_state (
  task_id    INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  gate_id    TEXT NOT NULL,
  result     TEXT NOT NULL CHECK (result IN ('pass','wait','reject')),
  wait_since INTEGER,
  deadline   INTEGER,
  resolution TEXT CHECK (resolution IN ('ask_user','allow_self_check','version_mismatch')),
  approved   INTEGER NOT NULL DEFAULT 0 CHECK (approved IN (0, 1)),
  PRIMARY KEY (task_id, gate_id)
);

CREATE TABLE software_task_checks (
  task_id INTEGER PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
  criteria TEXT NOT NULL,
  evidence TEXT NOT NULL DEFAULT '{}',
  reminded INTEGER NOT NULL DEFAULT 0 CHECK (reminded IN (0, 1)),
  decision TEXT CHECK (decision IN ('user_override', 'self_check')),
  extra_rounds INTEGER NOT NULL DEFAULT 0   -- Review rounds the user allowed after the first two
);

CREATE TABLE software_reviews (
  task_id INTEGER NOT NULL REFERENCES software_task_checks(task_id) ON DELETE CASCADE,
  round INTEGER NOT NULL CHECK (round >= 1),
  reviewer_id INTEGER NOT NULL REFERENCES members(id),
  findings TEXT,
  reminded INTEGER NOT NULL DEFAULT 0 CHECK (reminded IN (0, 1)),
  PRIMARY KEY (task_id, round)
);

-- Reviewers that did not submit a review after the reminder
CREATE TABLE software_review_skips (
  task_id INTEGER NOT NULL REFERENCES software_task_checks(task_id) ON DELETE CASCADE,
  member_id INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  PRIMARY KEY (task_id, member_id)
);

CREATE TABLE task_quota_failures (
  task_id         INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  member_id       INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  unknown_resets  INTEGER NOT NULL CHECK (unknown_resets BETWEEN 0 AND 2),
  PRIMARY KEY (task_id, member_id)
);

CREATE TABLE task_stage_history (
  id      INTEGER PRIMARY KEY,
  task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  stage   TEXT NOT NULL CHECK (stage IN ('clarify','plan','wait','run')),
  reason  TEXT CHECK (
    reason IS NULL OR (stage = 'wait' AND reason IN
      ('dependency','provider_busy','writer_lock','quota','memory','message_batch'))
  ),
  at      INTEGER NOT NULL DEFAULT (CAST(unixepoch('subsec') * 1000 AS INTEGER))
);
CREATE INDEX idx_task_stage_history_task ON task_stage_history(task_id, id);

-- User requests a failed turn had taken, and the plan it created for them
CREATE TABLE attempted_requests (
  message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
  plan_id    INTEGER REFERENCES plans(id) ON DELETE SET NULL
);

CREATE TABLE task_deps (
  task_id     INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  depends_on  INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  PRIMARY KEY (task_id, depends_on)
);

CREATE TABLE room_digests (
  room_id        INTEGER PRIMARY KEY REFERENCES rooms(id) ON DELETE CASCADE,
  decisions      TEXT NOT NULL,
  through_msg_id INTEGER NOT NULL,
  updated_by     INTEGER REFERENCES members(id) ON DELETE SET NULL,
  updated_at     INTEGER NOT NULL DEFAULT (unixepoch())
);

CREATE TABLE member_handoffs (
  id             INTEGER PRIMARY KEY AUTOINCREMENT,
  member_id      INTEGER NOT NULL UNIQUE REFERENCES members(id) ON DELETE CASCADE,
  text           TEXT NOT NULL,
  through_msg_id INTEGER NOT NULL,
  created_at     INTEGER NOT NULL DEFAULT (unixepoch())
);

-- Files sent to a room by an agent via hub_attach
CREATE TABLE attachments (
  id          INTEGER PRIMARY KEY,
  room_id     INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  message_id  INTEGER REFERENCES messages(id) ON DELETE SET NULL,
  member_id   INTEGER REFERENCES members(id) ON DELETE SET NULL,
  path        TEXT NOT NULL,                -- Path relative to the project folder, using '/' separators
  name        TEXT NOT NULL,
  mime        TEXT NOT NULL,
  bytes       INTEGER NOT NULL,
  sha256      TEXT NOT NULL,
  linked      INTEGER NOT NULL DEFAULT 0 CHECK (linked IN (0, 1)),
  note        TEXT,
  created_at  INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX idx_attachments_room ON attachments(room_id, id);
CREATE INDEX idx_attachments_message ON attachments(message_id);

-- Git state of the project folder, checked every 10 seconds while the room is active
CREATE TABLE room_git (
  room_id     INTEGER PRIMARY KEY REFERENCES rooms(id) ON DELETE CASCADE,
  branch      TEXT,
  upstream    TEXT,
  ahead       INTEGER NOT NULL DEFAULT 0,
  behind      INTEGER NOT NULL DEFAULT 0,
  dirty       INTEGER NOT NULL DEFAULT 0,  -- Number of modified files
  repo        TEXT,                        -- GitHub owner/name from the origin remote
  checked_at  INTEGER NOT NULL DEFAULT (unixepoch())
);

-- PR linked to the room by branch, agent mention, or user
CREATE TABLE room_prs (
  room_id     INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  repo        TEXT NOT NULL,
  number      INTEGER NOT NULL,
  linked_by   TEXT NOT NULL CHECK (linked_by IN ('branch','agent','user')),
  title       TEXT NOT NULL DEFAULT '',
  url         TEXT NOT NULL DEFAULT '',
  state       TEXT NOT NULL DEFAULT 'unknown',  -- open, draft, merged, closed, unknown
  checks      TEXT NOT NULL DEFAULT 'none',     -- pass, fail, pending, none
  failing     TEXT NOT NULL DEFAULT '',         -- Comma-separated names of failing checks
  review      TEXT NOT NULL DEFAULT '',         -- approved, changes_requested, review_required, ''
  conflict    INTEGER NOT NULL DEFAULT 0,
  additions   INTEGER NOT NULL DEFAULT 0,
  deletions   INTEGER NOT NULL DEFAULT 0,
  comments    INTEGER NOT NULL DEFAULT 0,
  checked_at  INTEGER,
  PRIMARY KEY (room_id, repo, number)
);

-- Agent command or tool permission requests awaiting user approval
CREATE TABLE permission_requests (
  id          INTEGER PRIMARY KEY,
  room_id     INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  member_id   INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  provider    TEXT NOT NULL,                -- claude_code or antigravity, matching members.app
  tool_name   TEXT NOT NULL DEFAULT '',     -- For example Bash or Edit
  input_json  TEXT NOT NULL DEFAULT '{}',   -- Original arguments of the blocked tool call
  command     TEXT NOT NULL DEFAULT '',     -- User-facing command, path, or summary
  rule        TEXT NOT NULL DEFAULT '',     -- Suggested rule in Claude syntax such as Bash(npx tsc:*), editable by the user
  dangerous   INTEGER NOT NULL DEFAULT 0,   -- 1 = matches the dangerous list and cannot be approved with Always Allow
  status      TEXT NOT NULL DEFAULT 'pending'
              CHECK (status IN ('pending','approved_once','approved_always','denied','expired')),
  delivery TEXT CHECK (delivery IN ('sending','failed','unconfirmed','delivered')),
  decided_note TEXT,
  created_at  INTEGER NOT NULL DEFAULT (unixepoch()),
  decided_at  INTEGER,
  task_id     INTEGER REFERENCES tasks(id) ON DELETE SET NULL  -- Task whose execution turn raised the request
);
CREATE INDEX idx_permreq_room ON permission_requests(room_id, status);

-- Approved rules. 'always' applies to the whole project.
-- 'once' applies only to one agent's next turn.
CREATE TABLE permission_rules (
  id          INTEGER PRIMARY KEY,
  project_id  INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  provider    TEXT NOT NULL,                -- claude_code or antigravity
  rule        TEXT NOT NULL,                -- Provider-specific rule string. Antigravity reads it from settings.json.
  scope       TEXT NOT NULL CHECK (scope IN ('once','always')),
  member_id   INTEGER REFERENCES members(id) ON DELETE SET NULL,  -- Agent allowed to use the rule when scope = 'once'
  preexisting INTEGER NOT NULL DEFAULT 0,   -- The rule predates Strix's settings change and must be preserved
  written     INTEGER NOT NULL DEFAULT 0,   -- For Antigravity, the rule is present in settings.json
  used        INTEGER NOT NULL DEFAULT 0,   -- For scope = 'once', whether the rule has been consumed
  created_at  INTEGER NOT NULL DEFAULT (unixepoch()),
  created_from_request INTEGER REFERENCES permission_requests(id) ON DELETE SET NULL
);
CREATE INDEX idx_permrules_project ON permission_rules(project_id, provider);

-- The Hub creates a token at install time and writes it to connected apps' MCP configuration
CREATE TABLE settings (
  key   TEXT PRIMARY KEY,                   -- 'local_token_hash', 'port', 'danger_patterns',
                                            -- 'context_budget_tokens' (8000), 'approval_retention_days' (90)
  value TEXT NOT NULL
);

-- Search Vietnamese text with or without diacritics
CREATE VIRTUAL TABLE messages_fts USING fts5(body, content='messages', content_rowid='id',
  tokenize='unicode61 remove_diacritics 2');
CREATE TRIGGER messages_ai AFTER INSERT ON messages BEGIN
  INSERT INTO messages_fts(rowid, body) VALUES (new.id, new.body);
END;
CREATE TRIGGER messages_ad AFTER DELETE ON messages BEGIN
  INSERT INTO messages_fts(messages_fts, rowid, body) VALUES ('delete', old.id, old.body);
END;

CREATE TABLE turn_usage (
  id INTEGER PRIMARY KEY,
  member_id INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  room_id INTEGER NOT NULL,
  provider TEXT NOT NULL,
  model TEXT,
  session TEXT,
  status TEXT NOT NULL CHECK (status IN ('running', 'ok', 'error', 'stopped', 'timed_out', 'interrupted')),
  source TEXT NOT NULL,
  input_tokens INTEGER,
  output_tokens INTEGER,
  cache_read_tokens INTEGER,
  cache_write_tokens INTEGER,
  thinking_tokens INTEGER,
  counters TEXT,
  created_at INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX idx_turn_usage_member ON turn_usage(member_id, id);
CREATE INDEX idx_turn_usage_room ON turn_usage(room_id);
CREATE TABLE turn_model_usage (
  turn_id INTEGER NOT NULL REFERENCES turn_usage(id) ON DELETE CASCADE,
  model TEXT NOT NULL,
  input_tokens INTEGER,
  output_tokens INTEGER,
  cache_read_tokens INTEGER,
  cache_write_tokens INTEGER,
  thinking_tokens INTEGER,
  cost_usd REAL,
  PRIMARY KEY (turn_id, model)
);
-- Revisions are immutable: a save that changes the name, description, instructions or documents
-- inserts a new row.
-- `skills.current_revision_id` points forward at `skill_revisions`. SQLite allows the forward
-- reference, and a new skill is inserted with NULL before its first revision sets the pointer.
-- `enabled` is the user's on/off switch. Only skills that are on and not archived reach agents.
CREATE TABLE skills (
  id                  INTEGER PRIMARY KEY,
  current_revision_id INTEGER REFERENCES skill_revisions(id),
  archived_at         INTEGER,
  enabled             INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
  proposed_by         TEXT,
  created_at          INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE TABLE skill_revisions (
  id           INTEGER PRIMARY KEY,
  skill_id     INTEGER NOT NULL REFERENCES skills(id),
  revision     INTEGER NOT NULL,
  name         TEXT NOT NULL,
  description  TEXT NOT NULL DEFAULT '',    -- "When to use": tells an agent when the skill fits
  instructions TEXT NOT NULL,
  created_at   INTEGER NOT NULL DEFAULT (unixepoch()),
  UNIQUE (skill_id, revision)
);
-- The skill revision an agent loaded for the final reply of a turn, kept as it was loaded.
CREATE TABLE message_skills (
  message_id        INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  skill_revision_id INTEGER NOT NULL REFERENCES skill_revisions(id),
  PRIMARY KEY (message_id, skill_revision_id)
);
-- Reference documents and scripts belong to one immutable skill revision. Content is stored once per hash.
CREATE TABLE skill_blobs (
  sha256     TEXT PRIMARY KEY,
  content    BLOB NOT NULL,
  size_bytes INTEGER NOT NULL
);
-- `kind` tells a document from a script. Only a script has an `interpreter`.
CREATE TABLE skill_revision_files (
  id          INTEGER PRIMARY KEY,
  revision_id INTEGER NOT NULL REFERENCES skill_revisions(id),
  name        TEXT NOT NULL,
  media_type  TEXT NOT NULL,
  size_bytes  INTEGER NOT NULL,
  sha256      TEXT NOT NULL REFERENCES skill_blobs(sha256),
  kind        TEXT NOT NULL DEFAULT 'document' CHECK (kind IN ('document', 'script')),
  interpreter TEXT CHECK (interpreter IS NULL OR interpreter IN ('sh', 'pwsh', 'python', 'node')),
  UNIQUE (revision_id, name COLLATE NOCASE)
);
-- Skill scripts the user always allows in a project. A changed script has another hash and asks again.
CREATE TABLE skill_script_trusts (
  id          INTEGER PRIMARY KEY,
  project_id  INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  skill_id    INTEGER NOT NULL REFERENCES skills(id),
  script_name TEXT NOT NULL,
  sha256      TEXT NOT NULL,
  created_at  INTEGER NOT NULL DEFAULT (unixepoch()),
  UNIQUE (project_id, skill_id, script_name, sha256)
);
-- The documents an agent received, whole or in part, during the turn that produced a final reply.
CREATE TABLE message_skill_documents (
  message_id             INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  skill_revision_file_id INTEGER NOT NULL REFERENCES skill_revision_files(id),
  PRIMARY KEY (message_id, skill_revision_file_id)
);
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
