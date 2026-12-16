ALTER TABLE members ADD COLUMN quota_until INTEGER;
CREATE INDEX idx_members_quota ON members(quota_until) WHERE quota_until IS NOT NULL;
-- Existing assignments lack pin provenance. Preserve them as explicit pins.
ALTER TABLE tasks ADD COLUMN provider_pinned INTEGER NOT NULL DEFAULT 1
    CHECK (provider_pinned IN (0, 1));
