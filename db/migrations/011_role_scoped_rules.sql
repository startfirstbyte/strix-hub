-- v10 -> v11: "Always allow" rule by the role
-- (#12). role_id NULL = the entire project as before;
-- has value = only the agent holding that role.
ALTER TABLE permission_rules ADD COLUMN role_id INTEGER REFERENCES roles(id) ON DELETE CASCADE;
