-- v7 -> v8: approve authorizes the agent (blocked commands waiting for the user to approve, rules have been browsed)

-- Request for authorization by the agent: order or tool rejected, waiting for user approval
CREATE TABLE permission_requests (
  id          INTEGER PRIMARY KEY,
  room_id     INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  member_id   INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  provider    TEXT NOT NULL,                -- claude_code or antigravity (equivalent to members.app)
  tool_name   TEXT NOT NULL DEFAULT '',     -- vd Bash, Edit
  input_json  TEXT NOT NULL DEFAULT '{}',   -- Parameters of the blocked device, such as the sending agent
  command     TEXT NOT NULL DEFAULT '',     -- current string for the user: Bash command, or route/shortcut
  rule        TEXT NOT NULL DEFAULT '',     -- rule of thumb for Claude, vd Bash(npx tsc:*); user modified
  dangerous   INTEGER NOT NULL DEFAULT 0,   -- 1 = hazardous list matching: not "always permitted"
  status      TEXT NOT NULL DEFAULT 'pending'
              CHECK (status IN ('pending','approved_once','approved_always','denied','expired')),
  decided_note TEXT,
  created_at  INTEGER NOT NULL DEFAULT (unixepoch()),
  decided_at  INTEGER
);
CREATE INDEX idx_permreq_room ON permission_requests(room_id, status);

-- "always" for every agent in the project; "once" for the next turn of an agent
CREATE TABLE permission_rules (
  id          INTEGER PRIMARY KEY,
  project_id  INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  provider    TEXT NOT NULL,                -- claude_code or antigravity
  rule        TEXT NOT NULL,                -- with the anti-gravity being the string entered into settings.json
  scope       TEXT NOT NULL CHECK (scope IN ('once','always')),
  member_id   INTEGER REFERENCES members(id) ON DELETE SET NULL,  -- agent is used, when scope = 'once'
  preexisting INTEGER NOT NULL DEFAULT 0,   -- The rule was already available in the agy file before Strix wrote: never delete
  written     INTEGER NOT NULL DEFAULT 0,   -- Anti-gravity: located in settings.json
  used        INTEGER NOT NULL DEFAULT 0,   -- scope = 'once': is used
  created_at  INTEGER NOT NULL DEFAULT (unixepoch()),
  created_from_request INTEGER REFERENCES permission_requests(id) ON DELETE SET NULL
);
CREATE INDEX idx_permrules_project ON permission_rules(project_id, provider);
