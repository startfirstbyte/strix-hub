-- v45 -> v46: index message references and hourly turn-limit lookups (#72).

CREATE INDEX idx_messages_reply_to ON messages(reply_to_id);
CREATE INDEX idx_messages_member_created ON messages(member_id, created_at);
CREATE INDEX idx_inbox_message ON inbox(message_id);
CREATE INDEX idx_tasks_result_msg ON tasks(result_msg_id);
CREATE INDEX idx_harness_completions_result_msg ON harness_completions(result_msg_id);
CREATE INDEX idx_attachments_message ON attachments(message_id);
