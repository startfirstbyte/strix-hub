-- A skill revision can bundle scripts next to its reference documents. Both are rows of
-- skill_revision_files, told apart by kind. Only a script has an interpreter. Existing rows are
-- documents.
ALTER TABLE skill_revision_files ADD COLUMN kind TEXT NOT NULL DEFAULT 'document' CHECK (kind IN ('document', 'script'));
ALTER TABLE skill_revision_files ADD COLUMN interpreter TEXT CHECK (interpreter IS NULL OR interpreter IN ('sh', 'pwsh', 'python', 'node'));
