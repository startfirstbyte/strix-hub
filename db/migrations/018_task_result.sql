-- messages of the job: the final
-- answer of the job-finished shift.
ALTER TABLE tasks ADD COLUMN result_msg_id INTEGER REFERENCES messages(id) ON DELETE SET NULL;
