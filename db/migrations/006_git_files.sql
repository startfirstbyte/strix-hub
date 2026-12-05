-- v5 -> v6: tệp đính kèm, nhánh git và PR của phòng

ALTER TABLE members ADD COLUMN git_branch TEXT;  -- nhánh trong thư mục của phiên (worktree), Hub tự đọc

-- File agent gửi vào phòng (hub_attach)
CREATE TABLE attachments (
  id          INTEGER PRIMARY KEY,
  room_id     INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  message_id  INTEGER REFERENCES messages(id) ON DELETE SET NULL,
  member_id   INTEGER REFERENCES members(id) ON DELETE SET NULL,
  path        TEXT NOT NULL,                -- tương đối với thư mục dự án, dấu '/'
  name        TEXT NOT NULL,
  mime        TEXT NOT NULL,
  bytes       INTEGER NOT NULL,
  sha256      TEXT NOT NULL,
  note        TEXT,
  created_at  INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX idx_attachments_room ON attachments(room_id, id);

-- Trạng thái git của thư mục dự án, Hub đọc mỗi 10 giây khi phòng hoạt động
CREATE TABLE room_git (
  room_id     INTEGER PRIMARY KEY REFERENCES rooms(id) ON DELETE CASCADE,
  branch      TEXT,
  upstream    TEXT,
  ahead       INTEGER NOT NULL DEFAULT 0,
  behind      INTEGER NOT NULL DEFAULT 0,
  dirty       INTEGER NOT NULL DEFAULT 0,  -- số file đang sửa
  repo        TEXT,                        -- owner/name từ remote origin trên GitHub
  checked_at  INTEGER NOT NULL DEFAULT (unixepoch())
);

-- PR gắn với phòng (theo nhánh, agent nhắc tới, hoặc người dùng gắn)
CREATE TABLE room_prs (
  room_id     INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  repo        TEXT NOT NULL,
  number      INTEGER NOT NULL,
  linked_by   TEXT NOT NULL CHECK (linked_by IN ('branch','agent','user')),
  title       TEXT NOT NULL DEFAULT '',
  url         TEXT NOT NULL DEFAULT '',
  state       TEXT NOT NULL DEFAULT 'unknown',  -- open, draft, merged, closed, unknown
  checks      TEXT NOT NULL DEFAULT 'none',     -- pass, fail, pending, none
  failing     TEXT NOT NULL DEFAULT '',         -- tên các check lỗi, cách nhau dấu phẩy
  review      TEXT NOT NULL DEFAULT '',         -- approved, changes_requested, review_required, ''
  conflict    INTEGER NOT NULL DEFAULT 0,
  additions   INTEGER NOT NULL DEFAULT 0,
  deletions   INTEGER NOT NULL DEFAULT 0,
  comments    INTEGER NOT NULL DEFAULT 0,
  checked_at  INTEGER,
  PRIMARY KEY (room_id, repo, number)
);
