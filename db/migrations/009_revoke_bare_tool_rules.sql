-- v8 -> v9: retrieve the rule of thumb of the tool running the command or edit the file.
-- V8 for bare `PowerShell` browser, equivalent to Bash(*):
-- the agent runs every command, including the dangerous command.

-- Report to the remaining open rooms of the affected project (or the latest room if there are no open rooms), before deleting
INSERT INTO messages(room_id, kind, body)
SELECT rm.id, 'event',
       'Strix đã thu hồi quy tắc quyền quá rộng: ' || group_concat(DISTINCT pr.rule) ||
       '. Quy tắc trần cho phép chạy mọi lệnh; agent sẽ xin lại từng lệnh cụ thể.'
FROM permission_rules pr
JOIN rooms rm ON rm.project_id = pr.project_id
  AND (rm.status = 'open'
       -- No more open rooms: sign in to the latest room so users can see when they reopen.
       OR (NOT EXISTS (SELECT 1 FROM rooms o WHERE o.project_id = pr.project_id AND o.status = 'open')
           AND rm.id = (SELECT max(l.id) FROM rooms l WHERE l.project_id = pr.project_id)))
WHERE pr.provider = 'claude_code'
  AND pr.rule IN ('PowerShell', 'Bash', 'Edit', 'Write', 'MultiEdit', 'NotebookEdit', '*')
GROUP BY rm.id;

DELETE FROM permission_rules
WHERE provider = 'claude_code'
  AND rule IN ('PowerShell', 'Bash', 'Edit', 'Write', 'MultiEdit', 'NotebookEdit', '*');
