-- v23 -> v24: remove Plan room permission mode.
-- Existing Plan rooms fall back to Auto, follow-up gating is cleared,
-- and any deferred Plan wakes (2 = assignment, 3 = chat) return to normal wakes.
UPDATE rooms
SET permission_mode = 'auto'
WHERE permission_mode = 'plan';

UPDATE rooms
SET plan_follow_up_required = 0
WHERE plan_follow_up_required != 0;

UPDATE inbox
SET wake = 1
WHERE wake IN (2, 3) AND delivered_at IS NULL;
