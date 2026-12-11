-- v16 -> v17: remove the flow "from the window into the room by
-- invitation link (hub_join)". Only agent left by the Strix open (launched_by_hub = 1).
-- For the former window member to leave the room (remove mark, Master/writer pointer, cancellation,
-- room event) is located in hub::remove_window_members, calling from db::prepare immediately after this file.
-- There is only the pure SQL:replace token (*) no longer in use,
-- and the member's sleep/free mark is deleted for the agent cycle to recalculate.
DELETE FROM settings WHERE key LIKE 'replace:%';
UPDATE members SET slept_at = NULL, idle_since = NULL;
