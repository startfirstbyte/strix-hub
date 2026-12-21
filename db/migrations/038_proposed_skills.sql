-- NULL means the user made the skill. Otherwise it holds the label of the member that proposed it.
ALTER TABLE skills ADD COLUMN proposed_by TEXT;
