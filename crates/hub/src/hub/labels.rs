use super::rooms::upsert_project;
use super::*;

impl Hub {
    pub(crate) fn list_labels(&self) -> Result<Vec<LabelView>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, name, builtin, writes_code, instructions FROM labels ORDER BY builtin DESC, id ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(LabelView {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    builtin: r.get::<_, i64>(2)? != 0,
                    writes_code: r.get::<_, i64>(3)? != 0,
                    instructions: r.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    pub(crate) fn create_label(&self, name: &str) -> Result<LabelView> {
        let trimmed = name.trim();
        if trimmed.is_empty() || trimmed.chars().count() > 30 || trimmed.contains(['\n', '\r']) {
            bail!("Label names must be 1 to 30 characters long with no line breaks");
        }
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, name, builtin, writes_code, instructions FROM labels ORDER BY builtin DESC, id ASC",
        )?;
        let existing: Vec<LabelView> = stmt
            .query_map([], |r| {
                Ok(LabelView {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    builtin: r.get::<_, i64>(2)? != 0,
                    writes_code: r.get::<_, i64>(3)? != 0,
                    instructions: r.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        if let Some(found) = existing
            .into_iter()
            .find(|l| text::same_name(trimmed, &l.name))
        {
            return Ok(found);
        }
        conn.execute(
            "INSERT INTO labels(name, builtin, writes_code, instructions) VALUES (?1, 0, 0, '')",
            [trimmed],
        )?;
        let id = conn.last_insert_rowid();
        Ok(LabelView {
            id,
            name: trimmed.to_string(),
            builtin: false,
            writes_code: false,
            instructions: String::new(),
        })
    }

    pub(crate) fn room_defaults(&self) -> Result<RoomDefaults> {
        let conn = self.conn();
        let latest: Option<(i64, String, Option<i64>)> = conn
            .query_row(
                "SELECT id, name, master_member_id FROM rooms ORDER BY id DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((rid, name, master_member_id)) = latest {
            let mut label_stmt = conn.prepare(
                "SELECT ml.label_id FROM member_labels ml JOIN labels l ON l.id = ml.label_id
                 WHERE ml.member_id = ?1 ORDER BY l.builtin DESC, l.id ASC",
            )?;
            let mut providers = Vec::with_capacity(3);
            for (provider_name, app) in [
                ("claude", "claude_code"),
                ("antigravity", "antigravity"),
                ("codex", "codex"),
            ] {
                let member: Option<(i64, Option<String>, Option<String>)> = conn
                    .query_row(
                        "SELECT id, model, effort FROM members
                         WHERE room_id = ?1 AND app = ?2 AND status != 'removed' ORDER BY id LIMIT 1",
                        params![rid, app],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let item = match member {
                    Some((mid, model, effort)) => {
                        let label_ids: Vec<i64> = label_stmt
                            .query_map([mid], |r| r.get(0))?
                            .collect::<Result<_, _>>()?;
                        RoomDefaultProvider {
                            provider: provider_name.to_string(),
                            enabled: true,
                            master: master_member_id == Some(mid),
                            label_ids,
                            model,
                            effort,
                        }
                    }
                    None => RoomDefaultProvider {
                        provider: provider_name.to_string(),
                        enabled: false,
                        master: false,
                        label_ids: vec![],
                        model: None,
                        effort: None,
                    },
                };
                providers.push(item);
            }
            return Ok(RoomDefaults {
                from_room: Some(RoomDefaultSource { name }),
                providers,
            });
        }

        let label_ids_for = |names: &[&str]| -> Result<Vec<i64>> {
            let mut ids = Vec::new();
            for name in names {
                if let Some(id) = conn
                    .query_row("SELECT id FROM labels WHERE name = ?1", [name], |r| {
                        r.get(0)
                    })
                    .optional()?
                {
                    ids.push(id);
                }
            }
            Ok(ids)
        };
        Ok(RoomDefaults {
            from_room: None,
            providers: vec![
                RoomDefaultProvider {
                    provider: "claude".to_string(),
                    enabled: true,
                    master: true,
                    label_ids: label_ids_for(&["Planning", "Code"])?,
                    model: None,
                    effort: None,
                },
                RoomDefaultProvider {
                    provider: "antigravity".to_string(),
                    enabled: true,
                    master: false,
                    label_ids: label_ids_for(&["Design", "Design review"])?,
                    model: None,
                    effort: None,
                },
                RoomDefaultProvider {
                    provider: "codex".to_string(),
                    enabled: false,
                    master: false,
                    label_ids: label_ids_for(&["Code"])?,
                    model: None,
                    effort: None,
                },
            ],
        })
    }

    pub(crate) fn create_labels_room(
        &self,
        folder: &str,
        providers: &[NewRoomProvider],
    ) -> Result<RoomInfo> {
        let folder = folder.trim();
        if folder.is_empty() {
            bail!("Choose a project folder");
        }
        let parsed = parse_room_providers(providers)?;

        let code = {
            let conn = self.conn();
            let tx = conn.unchecked_transaction()?;
            let project_id = upsert_project(&tx, folder)?;
            let code = loop {
                let c = random_code(4);
                let taken: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM rooms WHERE code=?1)",
                    [&c],
                    |r| r.get(0),
                )?;
                if !taken {
                    break c;
                }
            };
            insert_labels_room(&tx, &code, project_id, folder, &parsed)?;
            tx.commit()?;
            code
        };
        self.room_info(&code)
    }

    pub(crate) fn set_master(&self, code: &str, member_id: i64) -> Result<()> {
        let conn = self.conn();
        let rid = room_id(&conn, code)?;
        let m = member_by_id(&conn, member_id)?;
        if m.room_id != rid || m.status == "removed" {
            bail!("The member is not in this room");
        }
        if master::is_exhausted(&conn, member_id)? {
            bail!(
                "{} has reached its usage limit. {}",
                m.label,
                master::limit_hint(&conn, member_id)?
            );
        }
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE rooms SET master_member_id = ?1 WHERE id = ?2",
            params![member_id, rid],
        )?;
        tx.execute(
            "UPDATE members SET summary_seen_version = -1 WHERE room_id = ?1 AND status != 'removed'",
            [rid],
        )?;
        insert_event(&tx, rid, &format!("{} became Master.", m.label))?;
        tx.commit()?;
        Ok(())
    }

    /// Just for testing: replace the labels of a member with the built-in or custom labels named
    /// in `labels`. Name `Code` to make the member the writer.
    #[cfg(any(test, feature = "test-util"))]
    #[doc(hidden)]
    pub fn set_test_labels(&self, member_id: i64, labels: &[&str]) -> Result<()> {
        let label_ids = {
            let conn = self.conn();
            labels
                .iter()
                .map(|name| {
                    conn.query_row("SELECT id FROM labels WHERE name = ?1", [name], |r| {
                        r.get(0)
                    })
                    .map_err(|e| anyhow!("Label {name}: {e}"))
                })
                .collect::<Result<Vec<i64>>>()?
        };
        self.update_member_labels(member_id, &label_ids, None, None)
    }

    /// Just for testing: make `writer` the only member that writes code (it gets `Code`, every
    /// other member gets `Code review`), or with `None` give every member `Code`.
    #[cfg(any(test, feature = "test-util"))]
    #[doc(hidden)]
    pub fn set_test_writer(&self, code: &str, writer: Option<i64>) -> Result<()> {
        let members: Vec<i64> = {
            let conn = self.conn();
            let rid = room_id(&conn, code)?;
            conn.prepare("SELECT id FROM members WHERE room_id = ?1 AND status != 'removed'")?
                .query_map([rid], |r| r.get(0))?
                .collect::<Result<_, _>>()?
        };
        for id in members {
            let label = if writer.is_some_and(|w| w != id) {
                "Code review"
            } else {
                "Code"
            };
            self.set_test_labels(id, &[label])?;
        }
        Ok(())
    }

    pub(crate) fn update_member_labels(
        &self,
        member_id: i64,
        label_ids: &[i64],
        model: Option<Option<&str>>,
        effort: Option<Option<&str>>,
    ) -> Result<()> {
        let conn = self.conn();
        let m = member_by_id(&conn, member_id)?;
        if m.status == "removed" {
            bail!("{} has left the room", m.label);
        }
        let provider = crate::agents::Provider::parse(&m.app)?;
        let (cur_model, cur_effort): (Option<String>, Option<String>) = conn.query_row(
            "SELECT model, effort FROM members WHERE id = ?1",
            [member_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let (new_model, new_effort) = if model.is_some() || effort.is_some() {
            let req_model = match model {
                Some(inner) => inner,
                None => cur_model.as_deref(),
            };
            let req_effort = match effort {
                Some(inner) => inner,
                None => cur_effort.as_deref(),
            };
            let (norm_model, norm_effort) =
                crate::agents::normalize_provider_opts(provider, req_model, req_effort)?;
            (
                if model.is_some() {
                    norm_model
                } else {
                    cur_model
                },
                if effort.is_some() {
                    norm_effort
                } else {
                    cur_effort
                },
            )
        } else {
            (cur_model, cur_effort)
        };

        let mut unique_ids = Vec::with_capacity(label_ids.len());
        for &lid in label_ids {
            if !unique_ids.contains(&lid) {
                unique_ids.push(lid);
            }
        }
        let mut names = Vec::with_capacity(unique_ids.len());
        for &lid in &unique_ids {
            let name: String = conn
                .query_row("SELECT name FROM labels WHERE id = ?1", [lid], |r| r.get(0))
                .optional()?
                .ok_or_else(|| anyhow!("Label #{lid} does not exist"))?;
            names.push(name);
        }

        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM member_labels WHERE member_id = ?1",
            [member_id],
        )?;
        for &lid in &unique_ids {
            tx.execute(
                "INSERT INTO member_labels(member_id, label_id) VALUES (?1, ?2)",
                params![member_id, lid],
            )?;
        }
        if model.is_some() || effort.is_some() {
            tx.execute(
                "UPDATE members SET model = ?2, effort = ?3,
                    session_context_window = CASE WHEN model IS ?2 THEN session_context_window END
                 WHERE id = ?1",
                params![member_id, new_model, new_effort],
            )?;
        }
        tx.execute(
            "UPDATE members SET summary_seen_version = -1 WHERE room_id = ?1 AND status != 'removed'",
            [m.room_id],
        )?;
        let event = if names.is_empty() {
            format!("{}: no labels assigned", m.label)
        } else {
            format!("{}: {}", m.label, names.join(", "))
        };
        insert_event(&tx, m.room_id, &event)?;
        let woken = crate::tasks::on_member_labels_changed(&tx, m.room_id, member_id, &unique_ids)?;
        tx.commit()?;
        drop(conn);
        self.wake(&woken);
        Ok(())
    }
}

#[derive(Clone)]
pub(super) struct ParsedProvider {
    provider: crate::agents::Provider,
    master: bool,
    label_ids: Vec<i64>,
    model: Option<String>,
    effort: Option<String>,
}

/// Check the request and pick the Master. The database is not read here.
pub(super) fn parse_room_providers(providers: &[NewRoomProvider]) -> Result<Vec<ParsedProvider>> {
    if providers.is_empty() || providers.len() > 3 {
        bail!("Select one to three providers");
    }
    let mut parsed = Vec::with_capacity(providers.len());
    let mut master_count = 0usize;
    for item in providers {
        let provider = crate::agents::Provider::parse(&item.provider)?;
        if parsed
            .iter()
            .any(|p: &ParsedProvider| p.provider == provider)
        {
            bail!("Select each provider at most once per room");
        }
        if item.master {
            master_count += 1;
        }
        let (model, effort) = crate::agents::normalize_provider_opts(
            provider,
            item.model.as_deref(),
            item.effort.as_deref(),
        )?;
        let mut label_ids = Vec::with_capacity(item.label_ids.len());
        for &lid in &item.label_ids {
            if !label_ids.contains(&lid) {
                label_ids.push(lid);
            }
        }
        parsed.push(ParsedProvider {
            provider,
            master: item.master,
            label_ids,
            model,
            effort,
        });
    }
    if master_count > 1 {
        bail!("Each room can have only one Master");
    }
    if master_count == 0 {
        parsed[0].master = true;
    }
    Ok(parsed)
}

pub(super) fn load_label_names(
    conn: &Connection,
    providers: &[ParsedProvider],
) -> Result<HashMap<i64, String>> {
    let mut label_names: HashMap<i64, String> = HashMap::new();
    for item in providers {
        for &lid in &item.label_ids {
            if let std::collections::hash_map::Entry::Vacant(e) = label_names.entry(lid) {
                let name: String = conn
                    .query_row("SELECT name FROM labels WHERE id = ?1", [lid], |r| r.get(0))
                    .optional()?
                    .ok_or_else(|| anyhow!("Label #{lid} does not exist"))?;
                e.insert(name);
            }
        }
    }
    Ok(label_names)
}

/// Write a new room and its team, whose members work in `folder`. Return the room ID.
pub(super) fn insert_labels_room(
    conn: &Connection,
    code: &str,
    project_id: i64,
    folder: &str,
    team: &[ParsedProvider],
) -> Result<i64> {
    conn.execute(
        "INSERT INTO rooms(id, code, project_id, name, goal, mode, permission_mode, last_opened_at)
         VALUES (?1, ?2, ?3, 'New room', '', 'review', 'auto', unixepoch())",
        params![next_id(conn, "rooms")?, code, project_id],
    )?;
    let rid = conn.last_insert_rowid();

    let label_names = load_label_names(conn, team)?;
    let mut master_member_id: Option<i64> = None;
    for item in team {
        let mid = insert_room_provider(conn, rid, folder, item, &label_names)?;
        if item.master {
            master_member_id = Some(mid);
        }
    }
    conn.execute(
        "UPDATE rooms SET master_member_id = ?1 WHERE id = ?2",
        params![master_member_id, rid],
    )?;
    Ok(rid)
}

/// Add one provider to the room with its labels and launch event. Return the member ID.
fn insert_room_provider(
    conn: &Connection,
    rid: i64,
    folder: &str,
    item: &ParsedProvider,
    label_names: &HashMap<i64, String>,
) -> Result<i64> {
    let app = item.provider.app();
    let label = provider_display(app);
    let key = format!("mk_{}", random_code(10));
    let session = crate::agents::initial_cli_session(item.provider);
    conn.execute(
        "INSERT INTO members(id, room_id, app, label, model, effort, folder, session_key, launched_by_hub, status, last_seen_at, summary_seen_version, cli_session_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, 'waiting', unixepoch(), -1, ?9)",
        params![next_id(conn, "members")?, rid, app, label, item.model, item.effort, folder, key, session],
    )?;
    let mid = conn.last_insert_rowid();
    for &lid in &item.label_ids {
        conn.execute(
            "INSERT INTO member_labels(member_id, label_id) VALUES (?1, ?2)",
            params![mid, lid],
        )?;
    }
    let names: Vec<&str> = item
        .label_ids
        .iter()
        .filter_map(|id| label_names.get(id).map(String::as_str))
        .collect();
    let mut parts = Vec::new();
    if !names.is_empty() {
        parts.push(names.join(", "));
    }
    if item.master {
        parts.push("Master".to_string());
    }
    let event = if parts.is_empty() {
        format!("Strix launched {label}.")
    } else {
        format!("Strix launched {label} ({}).", parts.join("; "))
    };
    insert_event(conn, rid, &event)?;
    Ok(mid)
}
