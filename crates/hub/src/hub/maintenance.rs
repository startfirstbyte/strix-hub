use super::*;

impl Hub {
    /// Clean up old data according to the storage decision: request permission after 90 days, the inbox has been delivered
    /// After 14 days. No contact with the exchange content.`messages`).
    /// The return (license number, inbox line number) has been deleted.
    pub(crate) fn sweep_old_data(&self) -> Result<(usize, usize)> {
        let conn = self.conn();
        let requests = conn.execute(
            "DELETE FROM permission_requests WHERE created_at < unixepoch() - ?1",
            [PERMISSION_REQUEST_RETENTION_SECS],
        )?;
        let inbox = conn.execute(
            "DELETE FROM inbox WHERE delivered_at IS NOT NULL AND delivered_at < unixepoch() - ?1",
            [DELIVERED_INBOX_RETENTION_SECS],
        )?;
        Ok((requests, inbox))
    }
}
