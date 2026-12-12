ALTER TABLE permission_requests ADD COLUMN delivery TEXT CHECK (delivery IN ('sending','failed','unconfirmed','delivered'));
