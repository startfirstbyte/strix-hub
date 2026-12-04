-- ===== PRAGMA (chạy mỗi lần mở kết nối) =====
PRAGMA journal_mode = WAL;        -- đọc song song khi agent đang ghi stream
PRAGMA synchronous  = NORMAL;     -- an toàn với WAL, nhanh hơn FULL
PRAGMA foreign_keys = ON;
PRAGMA busy_timeout = 5000;
PRAGMA temp_store   = MEMORY;
PRAGMA mmap_size    = 268435456;  -- 256 MB

-- ===== 1. Danh mục model & role =====
CREATE TABLE providers (
  id          TEXT PRIMARY KEY,                 -- 'anthropic','google','openai','ollama'
  name        TEXT NOT NULL,
  kind        TEXT NOT NULL CHECK (kind IN ('api','cli','local')),
  color       TEXT NOT NULL,                    -- màu badge trên UI
  config_json TEXT NOT NULL DEFAULT '{}'        -- endpoint, đường dẫn CLI; key nằm ở OS keychain
);

CREATE TABLE models (
  id             TEXT PRIMARY KEY,              -- 'claude-opus-4', 'gemini-2.5-pro'
  provider_id    TEXT NOT NULL REFERENCES providers(id),
  display_name   TEXT NOT NULL,
  context_window INTEGER NOT NULL,
  price_in_mtok  REAL,                          -- USD / 1M token vào
  price_out_mtok REAL,
  is_enabled     INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE roles (                            -- Role template toàn cục
  id              INTEGER PRIMARY KEY,
  name            TEXT NOT NULL UNIQUE,         -- 'Architect','Coder','Reviewer','Tester'
  avatar_letter   TEXT NOT NULL,
  color           TEXT NOT NULL,
  default_prompt  TEXT NOT NULL,
  output_contract TEXT,                         -- vd: phải kết thúc bằng HANDOFF:/DONE
  tools_json      TEXT NOT NULL DEFAULT '[]',   -- ["fs.read","fs.write","shell"]
  created_at      INTEGER NOT NULL DEFAULT (unixepoch())
);

-- ===== 2. Project & Task =====
CREATE TABLE projects (
  id           INTEGER PRIMARY KEY,
  slug         TEXT NOT NULL UNIQUE,
  name         TEXT NOT NULL,
  repo_path    TEXT,                            -- thư mục local gắn với project
  turn_policy  TEXT NOT NULL DEFAULT 'manual'
               CHECK (turn_policy IN ('manual','lead','round_robin')),
  max_auto_turns INTEGER NOT NULL DEFAULT 6,
  task_seq     INTEGER NOT NULL DEFAULT 0,      -- sinh mã T-42
  archived_at  INTEGER,
  created_at   INTEGER NOT NULL DEFAULT (unixepoch()),
  updated_at   INTEGER NOT NULL DEFAULT (unixepoch())
);

-- Agent = Model + Role + prompt, gán ở cấp Project (Project roster)
CREATE TABLE agents_config (
  id            INTEGER PRIMARY KEY,
  project_id    INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  role_id       INTEGER NOT NULL REFERENCES roles(id),
  model_id      TEXT REFERENCES models(id),     -- NULL = role chưa gán model
  system_prompt TEXT,                           -- NULL = dùng roles.default_prompt
  params_json   TEXT NOT NULL DEFAULT '{"temperature":0.3}',
  is_lead       INTEGER NOT NULL DEFAULT 0,
  is_enabled    INTEGER NOT NULL DEFAULT 1,
  updated_at    INTEGER NOT NULL DEFAULT (unixepoch()),
  UNIQUE (project_id, role_id)
);

CREATE TABLE tasks (
  id            INTEGER PRIMARY KEY,
  project_id    INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  number        INTEGER NOT NULL,               -- hiển thị T-<number>
  title         TEXT NOT NULL,
  status        TEXT NOT NULL DEFAULT 'todo'
                CHECK (status IN ('todo','in_progress','waiting_user','blocked','done','failed','archived')),
  git_branch    TEXT,
  parent_task_id INTEGER REFERENCES tasks(id),  -- fork từ một task khác
  current_snapshot_id INTEGER,                  -- trỏ context_snapshots.id (không FK để tránh vòng)
  last_message_id     INTEGER,
  unread_count  INTEGER NOT NULL DEFAULT 0,
  pinned        INTEGER NOT NULL DEFAULT 0,
  created_at    INTEGER NOT NULL DEFAULT (unixepoch()),
  updated_at    INTEGER NOT NULL DEFAULT (unixepoch()),
  UNIQUE (project_id, number)
);
CREATE INDEX idx_tasks_sidebar ON tasks(project_id, status, updated_at DESC);
CREATE INDEX idx_tasks_attention ON tasks(status, updated_at DESC)
  WHERE status IN ('waiting_user','in_progress');

-- Override ở cấp Task (badge T trên UI)
CREATE TABLE task_agents (
  id               INTEGER PRIMARY KEY,
  task_id          INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  agent_config_id  INTEGER NOT NULL REFERENCES agents_config(id) ON DELETE CASCADE,
  role_id          INTEGER REFERENCES roles(id),  -- đổi vai vĩnh viễn trong task
  model_id         TEXT REFERENCES models(id),
  system_prompt    TEXT,
  params_json      TEXT,
  is_enabled       INTEGER NOT NULL DEFAULT 1,
  UNIQUE (task_id, agent_config_id)
);

-- ===== 3. Message & tham chiếu chéo =====
CREATE TABLE messages (
  id              INTEGER PRIMARY KEY,           -- tăng dần = thứ tự trong task
  task_id         INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  author_kind     TEXT NOT NULL CHECK (author_kind IN ('user','agent','system','tool')),
  agent_config_id INTEGER REFERENCES agents_config(id),
  role_id         INTEGER REFERENCES roles(id),  -- vai tại thời điểm nói (giữ lịch sử đổi vai)
  model_id        TEXT REFERENCES models(id),    -- model tại thời điểm nói
  role_is_temp    INTEGER NOT NULL DEFAULT 0,    -- đổi vai 1 lượt
  kind            TEXT NOT NULL DEFAULT 'chat'
                  CHECK (kind IN ('chat','handoff','role_change','model_change','snapshot','tool_call','tool_result')),
  content         TEXT NOT NULL DEFAULT '',
  content_json    TEXT,                          -- block có cấu trúc: diff, file, tool args
  status          TEXT NOT NULL DEFAULT 'done'
                  CHECK (status IN ('queued','thinking','streaming','done','error','cancelled','superseded')),
  reply_to_id     INTEGER REFERENCES messages(id),
  mentions_json   TEXT NOT NULL DEFAULT '[]',    -- [agent_config_id,...]
  token_count     INTEGER,                       -- token của chính content
  in_context      INTEGER NOT NULL DEFAULT 1,    -- 0 = user loại khỏi prompt
  created_at      INTEGER NOT NULL DEFAULT (unixepoch()),
  updated_at      INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX idx_messages_task     ON messages(task_id, id);
CREATE INDEX idx_messages_agent    ON messages(task_id, agent_config_id, id);
CREATE INDEX idx_messages_live     ON messages(status) WHERE status IN ('queued','thinking','streaming');

CREATE TABLE message_refs (                       -- trích dẫn chéo giữa agent
  from_message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  to_message_id   INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  ref_kind        TEXT NOT NULL CHECK (ref_kind IN ('quote','reply','continues','supersedes')),
  excerpt         TEXT,
  PRIMARY KEY (from_message_id, to_message_id, ref_kind)
);
CREATE INDEX idx_refs_to ON message_refs(to_message_id);

CREATE TABLE handoffs (
  id                INTEGER PRIMARY KEY,
  task_id           INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  from_agent_id     INTEGER REFERENCES agents_config(id),  -- NULL = user
  to_agent_id       INTEGER NOT NULL REFERENCES agents_config(id),
  source_message_id INTEGER REFERENCES messages(id),
  brief             TEXT NOT NULL,                -- yêu cầu ngắn cho agent nhận
  status            TEXT NOT NULL DEFAULT 'proposed'
                    CHECK (status IN ('proposed','approved','auto','rejected','completed')),
  snapshot_id       INTEGER,                      -- snapshot dùng khi chuyển giao
  created_at        INTEGER NOT NULL DEFAULT (unixepoch()),
  resolved_at       INTEGER
);
CREATE INDEX idx_handoffs_task ON handoffs(task_id, created_at);

CREATE TABLE agent_runs (                          -- mỗi lần gọi model
  id                INTEGER PRIMARY KEY,
  task_id           INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  message_id        INTEGER REFERENCES messages(id) ON DELETE SET NULL,
  agent_config_id   INTEGER NOT NULL REFERENCES agents_config(id),
  model_id          TEXT NOT NULL REFERENCES models(id),
  snapshot_id       INTEGER,                      -- snapshot đã gửi
  delta_from_msg_id INTEGER,                      -- delta bắt đầu từ message này
  prompt_hash       TEXT,                         -- tận dụng prompt cache của provider
  tokens_in         INTEGER, tokens_out INTEGER, tokens_cached INTEGER,
  cost_usd          REAL,
  latency_ms        INTEGER,
  error             TEXT,
  started_at        INTEGER NOT NULL DEFAULT (unixepoch()),
  finished_at       INTEGER
);
CREATE INDEX idx_runs_task ON agent_runs(task_id, started_at DESC);

-- ===== 4. Shared context =====
CREATE TABLE context_items (                       -- "facts" có cấu trúc, sửa được ở Inspector
  id               INTEGER PRIMARY KEY,
  project_id       INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  task_id          INTEGER REFERENCES tasks(id) ON DELETE CASCADE,  -- NULL = dùng chung cả project
  kind             TEXT NOT NULL CHECK (kind IN ('goal','decision','constraint','file','question','note')),
  key              TEXT,                          -- khóa logic để upsert, vd 'file:src/pay/index.ts'
  content          TEXT NOT NULL,
  file_path        TEXT,
  file_hash        TEXT,                          -- phát hiện file đổi → đánh dấu stale
  source_message_id INTEGER REFERENCES messages(id) ON DELETE SET NULL,
  author_agent_id  INTEGER REFERENCES agents_config(id),
  pinned           INTEGER NOT NULL DEFAULT 0,
  excluded         INTEGER NOT NULL DEFAULT 0,    -- ⊘ loại khỏi prompt
  priority         INTEGER NOT NULL DEFAULT 0,
  token_count      INTEGER,
  version          INTEGER NOT NULL DEFAULT 1,
  superseded_by    INTEGER REFERENCES context_items(id),
  created_at       INTEGER NOT NULL DEFAULT (unixepoch()),
  updated_at       INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE UNIQUE INDEX uq_ctx_key ON context_items(project_id, IFNULL(task_id,0), key)
  WHERE key IS NOT NULL AND superseded_by IS NULL;
CREATE INDEX idx_ctx_active ON context_items(task_id, kind, priority DESC)
  WHERE superseded_by IS NULL AND excluded = 0;

CREATE TABLE context_snapshots (                   -- bản tóm tắt nén theo version
  id                 INTEGER PRIMARY KEY,
  task_id            INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  version            INTEGER NOT NULL,
  parent_snapshot_id INTEGER REFERENCES context_snapshots(id),
  summary            TEXT NOT NULL,               -- văn bản đưa vào prompt
  summary_json       TEXT,                        -- {goal, decisions[], open_questions[], files[]}
  diff_from_parent   TEXT,                        -- phần thay đổi so với version trước
  covers_from_msg_id INTEGER REFERENCES messages(id),
  covers_to_msg_id   INTEGER REFERENCES messages(id),  -- delta = messages.id > giá trị này
  item_ids_json      TEXT NOT NULL DEFAULT '[]',  -- context_items có mặt trong snapshot
  token_count        INTEGER NOT NULL,
  created_by         TEXT NOT NULL CHECK (created_by IN ('auto','user','agent')),
  summarizer_model_id TEXT REFERENCES models(id),
  created_at         INTEGER NOT NULL DEFAULT (unixepoch()),
  UNIQUE (task_id, version)
);

-- ===== 5. Tìm kiếm FTS5 (external content, đồng bộ bằng trigger) =====
CREATE VIRTUAL TABLE messages_fts USING fts5(
  content, content='messages', content_rowid='id',
  tokenize = 'unicode61 remove_diacritics 2'    -- tìm tiếng Việt có/không dấu
);
CREATE VIRTUAL TABLE context_fts USING fts5(
  content, content='context_items', content_rowid='id',
  tokenize = 'unicode61 remove_diacritics 2'
);

-- FTS chỉ chứa message đã chốt (done/error/cancelled): stream không ghi FTS từng chunk
CREATE TRIGGER messages_ai AFTER INSERT ON messages BEGIN
  UPDATE tasks SET last_message_id = new.id, updated_at = unixepoch() WHERE id = new.task_id;
END;
CREATE TRIGGER messages_ai_fts AFTER INSERT ON messages
WHEN new.status IN ('done','error','cancelled') BEGIN
  INSERT INTO messages_fts(rowid, content) VALUES (new.id, new.content);
END;
CREATE TRIGGER messages_au_del AFTER UPDATE OF content, status ON messages
WHEN old.status IN ('done','error','cancelled') BEGIN
  INSERT INTO messages_fts(messages_fts, rowid, content) VALUES ('delete', old.id, old.content);
END;
CREATE TRIGGER messages_au_ins AFTER UPDATE OF content, status ON messages
WHEN new.status IN ('done','error','cancelled') BEGIN
  INSERT INTO messages_fts(rowid, content) VALUES (new.id, new.content);
END;
CREATE TRIGGER messages_ad AFTER DELETE ON messages
WHEN old.status IN ('done','error','cancelled') BEGIN
  INSERT INTO messages_fts(messages_fts, rowid, content) VALUES ('delete', old.id, old.content);
END;

CREATE TRIGGER ctx_ai AFTER INSERT ON context_items BEGIN
  INSERT INTO context_fts(rowid, content) VALUES (new.id, new.content);
END;
CREATE TRIGGER ctx_au AFTER UPDATE OF content ON context_items BEGIN
  INSERT INTO context_fts(context_fts, rowid, content) VALUES ('delete', old.id, old.content);
  INSERT INTO context_fts(rowid, content) VALUES (new.id, new.content);
END;
CREATE TRIGGER ctx_ad AFTER DELETE ON context_items BEGIN
  INSERT INTO context_fts(context_fts, rowid, content) VALUES ('delete', old.id, old.content);
END;

-- ===== 6. View: cấu hình agent hiệu lực cho một task (Task override > Project) =====
CREATE VIEW v_task_agents AS
SELECT t.id AS task_id, ac.id AS agent_config_id,
       COALESCE(ta.role_id, ac.role_id)                         AS role_id,
       COALESCE(ta.model_id, ac.model_id)                       AS model_id,
       COALESCE(ta.system_prompt, ac.system_prompt, r.default_prompt) AS system_prompt,
       COALESCE(ta.params_json, ac.params_json)                 AS params_json,
       CASE WHEN ta.id IS NULL THEN 'P' ELSE 'T' END            AS source,
       ac.is_lead
FROM tasks t
JOIN agents_config ac ON ac.project_id = t.project_id AND ac.is_enabled = 1
JOIN roles r ON r.id = COALESCE(
       (SELECT role_id FROM task_agents x WHERE x.task_id = t.id AND x.agent_config_id = ac.id),
       ac.role_id)
LEFT JOIN task_agents ta ON ta.task_id = t.id AND ta.agent_config_id = ac.id
WHERE COALESCE(ta.is_enabled, 1) = 1;
