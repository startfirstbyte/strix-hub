use super::{secrets::SecretStore, *};
use crate::Hub;
use anyhow::{Result, ensure};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering::SeqCst},
};

const VALUE: &str = "sensitive-MCP-test-value";
#[derive(Default)]
struct Fake {
    entries: Mutex<BTreeMap<String, String>>,
    locked: AtomicBool,
    windows: AtomicBool,
    fail_set: AtomicBool,
    fail_delete: AtomicBool,
    on_write: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}
impl SecretStore for Fake {
    fn check_size(&self, value: &str) -> Result<()> {
        if self.windows.load(SeqCst) {
            secrets::check_windows_size(value)?;
        }
        Ok(())
    }
    fn get(&self, name: &str) -> Result<Option<String>> {
        ensure!(!self.locked.load(SeqCst), VALUE);
        Ok(self.entries.lock().unwrap().get(name).cloned())
    }
    fn set(&self, name: &str, value: &str) -> Result<()> {
        ensure!(!self.locked.load(SeqCst), VALUE);
        self.entries
            .lock()
            .unwrap()
            .insert(name.into(), value.into());
        if let Some(hook) = self.on_write.lock().unwrap().take() {
            hook();
        }
        ensure!(!self.fail_set.load(SeqCst), VALUE);
        Ok(())
    }
    fn delete(&self, name: &str) -> Result<()> {
        ensure!(!self.fail_delete.load(SeqCst), VALUE);
        self.entries.lock().unwrap().remove(name);
        Ok(())
    }
}

fn setup() -> (Hub, Arc<Fake>) {
    let hub = Hub::new(crate::db::open_in_memory().unwrap());
    let fake = Arc::new(Fake::default());
    assert!(hub.mcp_secrets.set(Secrets::new(fake.clone())).is_ok());
    (hub, fake)
}
fn draft() -> Draft {
    Draft {
        name: "blender".into(),
        command: "uvx".into(),
        args: vec!["blender-mcp".into()],
        shared: true,
        env: BTreeMap::from([("TOKEN".into(), Some(VALUE.into()))]),
    }
}
fn allow() -> ToolPolicy {
    ToolPolicy {
        policy: Policy::Allow,
        read_only: true,
        fingerprint: "original".into(),
    }
}
fn pending(h: &Hub) -> usize {
    h.conn()
        .query_row("SELECT count(*) FROM mcp_secret_garbage", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn mcp_names_are_validated() {
    let (h, _) = setup();
    for name in [
        "",
        "strix",
        "Upper",
        "bad.name",
        "other/server",
        &"x".repeat(33),
    ] {
        assert!(
            h.create_mcp_server(Draft {
                name: name.into(),
                ..draft()
            })
            .is_err()
        );
    }
    for name in ["", "1TOKEN", "STRIX_KEY", "strix_key", "BAD-NAME"] {
        assert!(
            h.create_mcp_server(Draft {
                env: BTreeMap::from([(name.into(), Some(VALUE.into()))]),
                ..draft()
            })
            .is_err()
        );
    }
    h.create_mcp_server(draft()).unwrap();
    assert!(h.create_mcp_server(draft()).is_err());
    h.cleanup_garbage().unwrap();
    assert_eq!(pending(&h), 0);
}

#[test]
fn mcp_secrets_stay_out_of_storage_errors_and_logs() {
    let (h, fake) = setup();
    let logs = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(logs.reopen().unwrap())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        let id = h.create_mcp_server(draft()).unwrap().id;
        assert_eq!(h.launch_definition(id).unwrap().env["TOKEN"], VALUE);
        let conn = h.conn();
        let mut tables = conn
            .prepare("SELECT name FROM sqlite_schema WHERE type='table'")
            .unwrap();
        for name in tables.query_map([], |r| r.get::<_, String>(0)).unwrap() {
            let mut stmt = conn
                .prepare(&format!("SELECT * FROM \"{}\"", name.unwrap()))
                .unwrap();
            let columns = stmt.column_count();
            let mut rows = stmt.query([]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                for i in 0..columns {
                    if let Ok(bytes) = row.get_ref(i).unwrap().as_bytes() {
                        assert!(!String::from_utf8_lossy(bytes).contains(VALUE));
                    }
                }
            }
        }
        drop(tables);
        drop(conn);
        fake.locked.store(true, SeqCst);
        assert_eq!(review(&h).1, Trust::CredentialStoreUnavailable);
        for hub in [&h, &Hub::new(crate::db::open_in_memory().unwrap())] {
            let error = hub.create_mcp_server(draft()).err().unwrap();
            assert_eq!(format!("{error:#}"), "MCP credential store unavailable");
            assert_eq!(pending(hub), 0);
        }
    });
    assert!(
        !std::fs::read_to_string(logs.path())
            .unwrap()
            .contains(VALUE)
    );
}

#[test]
fn mcp_tampering_requires_explicit_confirmation() {
    let (h, _) = setup();
    let id = h.create_mcp_server(draft()).unwrap().id;
    h.set_tool_policy(id, "list", allow()).unwrap();
    for sql in [
        "UPDATE mcp_servers SET command='edited'",
        "UPDATE mcp_servers SET enabled=1",
        "UPDATE mcp_tool_policies SET policy='block'",
    ] {
        h.conn().execute(sql, []).unwrap();
        let (digest, state) = review(&h);
        assert_eq!(state, Trust::NeedsConfirmation);
        assert!(h.launch_definition(id).is_err());
        assert!(h.set_enabled(id, false).is_err());
        assert!(h.update_mcp_server(id, draft()).is_err());
        assert!(h.save_tool_list(id, &[]).is_err());
        assert!(h.reset_tool_policy(id, "list", "changed".into()).is_err());
        h.confirm(id, &digest).unwrap();
        h.launch_definition(id).unwrap();
    }
    h.conn()
        .execute("UPDATE mcp_servers SET command='again'", [])
        .unwrap();
    h.delete_mcp_server(id).unwrap();
}

#[test]
fn mcp_policy_and_revision() {
    let (h, _) = setup();
    let id = h.create_mcp_server(draft()).unwrap().id;
    assert_eq!(h.set_enabled(id, true).unwrap().revision, 2);
    h.set_tool_policy(id, "list", allow()).unwrap();
    let reset = h.reset_tool_policy(id, "list", "new".into()).unwrap();
    assert_eq!(reset.policies["list"].policy, Policy::Ask);
    assert!(!reset.policies["list"].read_only);
    h.save_tool_list(id, &[serde_json::json!({"name":"list"})])
        .unwrap();
    let mut update = draft();
    update.env.insert("TOKEN".into(), None);
    let same = h.update_mcp_server(id, update).unwrap();
    assert_eq!(same.revision, 2);
    assert!(same.tools.is_some());
    assert_eq!(h.launch_definition(id).unwrap().env["TOKEN"], VALUE);
    let edited = h
        .update_mcp_server(
            id,
            Draft {
                args: vec![],
                ..draft()
            },
        )
        .unwrap();
    assert!(edited.policies.is_empty() && edited.tools.is_none());
    assert_eq!(edited.revision, 3);
}

fn rotate() -> Draft {
    Draft {
        env: BTreeMap::from([("TOKEN".into(), Some("rotated".into()))]),
        ..draft()
    }
}
fn fail_before(h: &Hub, event: &str) {
    h.conn()
        .execute_batch(&format!(
            "CREATE TRIGGER interrupt BEFORE {event} BEGIN SELECT RAISE(ABORT,'interrupted'); END;"
        ))
        .unwrap();
}

#[test]
fn mcp_failed_save_or_rotation_preserves_previous_state() {
    for existing in [false, true] {
        for phase in ["record", "write", "switch"] {
            let (h, fake) = setup();
            let prior = existing.then(|| h.create_mcp_server(draft()).unwrap());
            h.secrets().unwrap().key(true).unwrap();
            match phase {
                "record" => fail_before(&h, "INSERT ON mcp_secret_garbage"),
                "write" => fake.fail_set.store(true, SeqCst),
                _ => fail_before(&h, "DELETE ON mcp_secret_garbage"),
            }
            let result = match &prior {
                Some(server) => h.update_mcp_server(server.id, rotate()),
                None => h.create_mcp_server(draft()),
            };
            assert!(!format!("{:#}", result.err().unwrap()).contains(VALUE));
            h.conn()
                .execute_batch("DROP TRIGGER IF EXISTS interrupt")
                .unwrap();
            h.cleanup_garbage().unwrap();
            assert_eq!(pending(&h), 0);
            assert_eq!(
                fake.entries.lock().unwrap().len(),
                1 + usize::from(existing)
            );
            if let Some(server) = prior {
                assert_eq!(h.launch_definition(server.id).unwrap().env["TOKEN"], VALUE);
            } else {
                assert!(h.list_mcp_servers().unwrap().is_empty());
            }
        }
    }
}

#[test]
fn mcp_delete_and_retirement_are_recoverable() {
    for deleting in [true, false] {
        for fail_delete in [true, false] {
            let (h, fake) = setup();
            let server = h.create_mcp_server(draft()).unwrap();
            let id = server.id;
            h.set_tool_policy(id, "list", allow()).unwrap();
            fail_before(&h, "INSERT ON mcp_secret_garbage");
            assert!(h.delete_mcp_server(id).is_err());
            assert!(
                h.launch_definition(id)
                    .unwrap()
                    .server
                    .policies
                    .contains_key("list")
            );
            h.conn().execute_batch("DROP TRIGGER interrupt").unwrap();
            if fail_delete {
                fake.fail_delete.store(true, SeqCst);
            } else {
                h.conn()
                    .execute_batch(&format!(
                        "CREATE TRIGGER interrupt BEFORE DELETE ON mcp_secret_garbage
                     WHEN OLD.entry='mcp-server-{}'
                     BEGIN SELECT RAISE(ABORT,'interrupted'); END;",
                        server.secret_rev
                    ))
                    .unwrap();
            }
            if deleting {
                h.delete_mcp_server(id).unwrap();
                assert_eq!(
                    h.conn()
                        .query_row("SELECT count(*) FROM mcp_tool_policies", [], |r| r
                            .get::<_, i64>(0))
                        .unwrap(),
                    0
                );
            } else {
                h.update_mcp_server(id, rotate()).unwrap();
                assert_eq!(h.launch_definition(id).unwrap().env["TOKEN"], "rotated");
            }
            assert_eq!(pending(&h), 1);
            fake.fail_delete.store(false, SeqCst);
            h.conn().execute_batch("DROP TRIGGER IF EXISTS interrupt; INSERT INTO mcp_secret_garbage VALUES ('mcp-mac-key');").unwrap();
            h.cleanup_garbage().unwrap();
            assert_eq!(pending(&h), 1);
            assert!(fake.get("mcp-mac-key").unwrap().is_some());
            assert_eq!(
                fake.entries.lock().unwrap().len(),
                if deleting { 1 } else { 2 }
            );
        }
    }
}

#[test]
fn mcp_rotation_detects_concurrent_edits_without_holding_the_connection() {
    let (hub, fake) = setup();
    let hub = Arc::new(hub);
    let id = hub.create_mcp_server(draft()).unwrap().id;
    let concurrent = Arc::clone(&hub);
    *fake.on_write.lock().unwrap() = Some(Box::new(move || {
        concurrent.set_enabled(id, true).unwrap();
    }));
    let error = hub.update_mcp_server(id, rotate()).err().unwrap();
    assert!(error.to_string().contains("changed"));
    assert_eq!(pending(&hub), 1);
    hub.cleanup_garbage().unwrap();
    let saved = hub.launch_definition(id).unwrap();
    assert!(saved.server.enabled);
    assert_eq!(saved.env["TOKEN"], VALUE);
    assert_eq!(pending(&hub), 0);
}

fn review(h: &Hub) -> (String, Trust) {
    let ListedServer::Valid { digest, state, .. } = h.list_mcp_servers().unwrap().pop().unwrap()
    else {
        panic!("expected readable definition")
    };
    (digest, state)
}

#[test]
fn mcp_replace_lost_credentials_preserves_policy() {
    let (h, fake) = setup();
    let server = h.create_mcp_server(draft()).unwrap();
    h.set_tool_policy(server.id, "list", allow()).unwrap();
    let entry = format!("mcp-server-{}", server.secret_rev);
    fake.delete(&entry).unwrap();
    let mut partial = draft();
    partial.env.insert("TOKEN".into(), None);
    assert!(h.update_mcp_server(server.id, partial).is_err());
    let updated = h.update_mcp_server(server.id, rotate()).unwrap();
    assert_eq!(updated.policies["list"].policy, Policy::Allow);
    assert_eq!(
        h.launch_definition(server.id).unwrap().env["TOKEN"],
        "rotated"
    );
    fake.set(
        &format!("mcp-server-{}", updated.secret_rev),
        "invalid json",
    )
    .unwrap();
    h.update_mcp_server(server.id, draft()).unwrap();
    assert_eq!(h.launch_definition(server.id).unwrap().env["TOKEN"], VALUE);
}

#[test]
fn mcp_lost_key_and_stale_confirmation() {
    let (h, fake) = setup();
    let id = h.create_mcp_server(draft()).unwrap().id;
    fake.delete("mcp-mac-key").unwrap();
    let (digest, state) = review(&h);
    assert_eq!(state, Trust::NeedsConfirmation);
    assert!(h.launch_definition(id).is_err());
    h.conn()
        .execute("UPDATE mcp_servers SET command='edited'", [])
        .unwrap();
    assert!(h.confirm(id, &digest).is_err());
    let (fresh, state) = review(&h);
    assert_eq!(state, Trust::NeedsConfirmation);
    h.confirm(id, &fresh).unwrap();
    assert_eq!(review(&h).1, Trust::Trusted);
}

#[test]
fn mcp_windows_limit_precedes_staging() {
    let (h, fake) = setup();
    fake.windows.store(true, SeqCst);
    secrets::check_windows_size(&"😀".repeat(640)).unwrap();
    let mut oversized = draft();
    oversized.env.insert("TOKEN".into(), Some("😀".repeat(640)));
    let error = h.create_mcp_server(oversized).err().unwrap();
    assert!(error.to_string().contains("2560"));
    assert_eq!(pending(&h), 0);
    assert!(fake.entries.lock().unwrap().is_empty());
}

#[test]
fn mcp_invalid_row_is_removable_and_other_servers_visible() {
    let (h, _) = setup();
    let broken = h.create_mcp_server(draft()).unwrap();
    let other = h
        .create_mcp_server(Draft {
            name: "other".into(),
            ..draft()
        })
        .unwrap();
    h.conn()
        .execute("UPDATE mcp_servers SET args='[1]' WHERE id=?", [broken.id])
        .unwrap();
    let rows = h.list_mcp_servers().unwrap();
    assert!(matches!(&rows[0],ListedServer::Invalid{id,name} if *id==broken.id && name=="blender"));
    assert!(
        matches!(&rows[1],ListedServer::Valid{server,state:Trust::Trusted,..} if server.id==other.id)
    );
    h.delete_mcp_server(broken.id).unwrap();
    assert_eq!(h.list_mcp_servers().unwrap().len(), 1);
}

#[test]
fn mcp_unchanged_save_and_rename_keep_credentials_revision_and_tools() {
    for env in [BTreeMap::new(), draft().env] {
        let (hub, fake) = setup();
        let original = hub
            .create_mcp_server(Draft {
                env: env.clone(),
                ..draft()
            })
            .unwrap();
        let cached = hub
            .save_tool_list(original.id, &[serde_json::json!({"name":"list"})])
            .unwrap();
        fake.fail_set.store(true, SeqCst);
        for name in ["blender", "renamed"] {
            let updated = hub
                .update_mcp_server(
                    original.id,
                    Draft {
                        name: name.into(),
                        env: env.clone(),
                        ..draft()
                    },
                )
                .unwrap();
            assert_eq!(updated.name, name);
            assert_eq!(updated.secret_rev, original.secret_rev);
            assert_eq!(updated.revision, original.revision);
            assert_eq!(updated.tools, cached.tools);
            assert_eq!(pending(&hub), 0);
            hub.launch_definition(original.id).unwrap();
        }
    }
}
