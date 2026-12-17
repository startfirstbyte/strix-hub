ALTER TABLE inbox ADD COLUMN turn_read_mark INTEGER;

-- Older Hubs did not record which requests their active turns read.
-- Recover the latest wake per running recipient using the previous reply check.
UPDATE inbox AS i
SET turn_read_mark = i.message_id
WHERE i.delivered_at IS NOT NULL
  AND i.member_id IN (
      SELECT id FROM members
      WHERE launched_by_hub = 1 AND (status = 'working' OR pid IS NOT NULL)
        AND (last_seen_at IS NULL OR i.delivered_at >= last_seen_at)
  )
  AND i.message_id = (
      SELECT max(w.message_id) FROM inbox w JOIN messages msg ON msg.id = w.message_id
      WHERE w.member_id = i.member_id AND w.wake = 1 AND w.delivered_at IS NOT NULL
        AND msg.member_id IS NULL AND msg.kind = 'chat'
  );

CREATE INDEX idx_inbox_turn_read ON inbox(member_id) WHERE turn_read_mark IS NOT NULL;
