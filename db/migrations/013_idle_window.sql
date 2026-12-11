-- v12 -> v13: the window session lasts 15 minutes without work and then goes to sleep (#20).
ALTER TABLE members ADD COLUMN idle_since INTEGER;
ALTER TABLE members ADD COLUMN slept_at INTEGER;
