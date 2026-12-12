ALTER TABLE rooms ADD COLUMN permission_mode TEXT
    CHECK (permission_mode IN ('auto','manual','accept_edits','plan'));
