-- v14 -> v15: Master role, identified by template_id. Users have created a role called "Master"
-- by themselves and that role becomes Master (keeping their instructions); seed_roles adds a template role.
UPDATE roles SET template_id = 'master'
 WHERE id = (SELECT id FROM roles WHERE template_id IS NULL AND lower(name) = 'master' ORDER BY id LIMIT 1)
   AND NOT EXISTS (SELECT 1 FROM roles WHERE template_id = 'master');
