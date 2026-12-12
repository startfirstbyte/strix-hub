ALTER TABLE rooms ADD COLUMN plan_follow_up_required INTEGER NOT NULL DEFAULT 0
    CHECK (plan_follow_up_required IN (0,1));

UPDATE rooms SET plan_follow_up_required = 1
WHERE permission_mode IS NOT 'plan' AND EXISTS (
    SELECT 1 FROM members m JOIN inbox i ON i.member_id = m.id
    JOIN messages msg ON msg.id = i.message_id
    WHERE m.room_id = rooms.id AND m.status != 'removed' AND i.delivered_at IS NULL
      AND (i.wake = 3 OR (i.wake = 2 AND EXISTS (
          SELECT 1 FROM tasks t
          WHERE t.id = msg.task_id AND t.member_id = m.id AND t.status = 'queued'
      )))
);
