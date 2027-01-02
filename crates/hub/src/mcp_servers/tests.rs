pub(crate) mod client;
pub(crate) mod gate;
mod management;
mod proposals;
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
    on_read: Mutex<Option<Box<dyn FnOnce() + Send>>>,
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
        if name.starts_with("mcp-server-") {
            let hook = self.on_read.lock().unwrap().take();
            if let Some(hook) = hook {
                hook();
            }
        }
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

/// A Hub with an in-memory credential store, for tests outside this module.
pub(crate) fn test_hub() -> Hub {
    setup().0
}

fn setup() -> (Hub, Arc<Fake>) {
    with_fake_secrets(Hub::new(crate::db::open_in_memory().unwrap()))
}

fn with_fake_secrets(hub: Hub) -> (Hub, Arc<Fake>) {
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
    let mut revision = 1;
    h.set_tool_policy(id, revision, "list", &allow()).unwrap();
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
        assert!(h.save_tool_list(id, revision, &[]).is_err());
        assert!(
            h.reset_tool_policy(id, revision, "list", "changed")
                .is_err()
        );
        revision = h.confirm(id, &digest).unwrap().revision;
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
    h.set_tool_policy(id, 2, "list", &allow()).unwrap();
    let reset = h.reset_tool_policy(id, 2, "list", "new").unwrap();
    assert_eq!(reset.policies["list"].policy, Policy::Ask);
    assert!(!reset.policies["list"].read_only);
    h.save_tool_list(id, 2, &[serde_json::json!({"name":"list"})])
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
            h.set_tool_policy(id, 1, "list", &allow()).unwrap();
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
    h.set_tool_policy(server.id, 1, "list", &allow()).unwrap();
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
    for (set, readable_name) in [
        ("args='[1]'", true),
        ("command=CAST(x'ff' AS TEXT)", true),
        ("secret_rev=x'00'", true),
        ("secret_rev=CAST(x'ff' AS TEXT)", true),
        ("name=x'00'", false),
        ("name=CAST(x'ff' AS TEXT)", false),
    ] {
        let (h, _) = setup();
        let broken = h.create_mcp_server(draft()).unwrap();
        let other = h
            .create_mcp_server(Draft {
                name: "other".into(),
                ..draft()
            })
            .unwrap();
        h.conn()
            .execute(
                &format!("UPDATE mcp_servers SET {set} WHERE id=?"),
                [broken.id],
            )
            .unwrap();
        let rows = h.list_mcp_servers().unwrap();
        assert_eq!(rows.len(), 2, "{set}");
        let expected = readable_name.then_some("blender");
        assert!(
            rows.iter().any(|row| matches!(row,
                ListedServer::Invalid { id, name }
                    if *id == broken.id && name.as_deref() == expected)),
            "{set}"
        );
        assert!(
            rows.iter().any(|row| matches!(row,
                ListedServer::Valid { server, state: Trust::Trusted, .. }
                    if server.id == other.id)),
            "{set}"
        );
        h.delete_mcp_server(broken.id).unwrap();
        assert_eq!(h.list_mcp_servers().unwrap().len(), 1, "{set}");
        h.launch_definition(other.id).unwrap();
    }
}

#[test]
fn mcp_changed_definition_never_loosens_a_policy() {
    for (policy, read_only, fingerprint, expected, still_read_only) in [
        (Policy::Allow, true, "original", Policy::Ask, false),
        (Policy::Ask, true, "original", Policy::Ask, false),
        (Policy::Block, true, "original", Policy::Block, false),
        // The user already chose for the new definition.
        (Policy::Allow, true, "new", Policy::Allow, true),
        (Policy::Block, false, "new", Policy::Block, false),
    ] {
        let (h, _) = setup();
        let id = h.create_mcp_server(draft()).unwrap().id;
        let chosen = ToolPolicy {
            policy,
            read_only,
            fingerprint: fingerprint.into(),
        };
        let saved = h.set_tool_policy(id, 1, "list", &chosen).unwrap();
        assert_eq!(saved.policies["list"].policy, policy);
        let kept = &h.reset_tool_policy(id, 1, "list", "new").unwrap().policies["list"];
        assert_eq!(kept.policy, expected, "{policy:?} {fingerprint}");
        assert_eq!(kept.read_only, still_read_only, "{policy:?} {fingerprint}");
        assert_eq!(kept.fingerprint, "new");
    }
}

#[test]
fn mcp_tool_writes_for_an_old_revision_are_rejected() {
    let (h, _) = setup();
    let id = h.create_mcp_server(draft()).unwrap().id;
    let edited = h
        .update_mcp_server(
            id,
            Draft {
                command: "other".into(),
                ..draft()
            },
        )
        .unwrap();
    let tools = [serde_json::json!({"name":"list"})];
    for result in [
        h.set_tool_policy(id, 1, "list", &allow()),
        h.reset_tool_policy(id, 1, "list", "new"),
        h.save_tool_list(id, 1, &tools),
    ] {
        assert!(result.err().unwrap().to_string().contains("changed"));
    }
    let current = h.launch_definition(id).unwrap().server;
    assert!(current.policies.is_empty() && current.tools.is_none());
    h.set_tool_policy(id, edited.revision, "list", &allow())
        .unwrap();
}

#[test]
fn mcp_credential_error_kind_hides_the_error_text() {
    for (error, kind) in [
        (
            keyring::Error::NoStorageAccess(VALUE.into()),
            "no_storage_access",
        ),
        (
            keyring::Error::PlatformFailure(VALUE.into()),
            "platform_failure",
        ),
        (
            keyring::Error::BadEncoding(VALUE.as_bytes().to_vec()),
            "bad_encoding",
        ),
    ] {
        assert_eq!(secrets::error_kind(&error.into()), kind);
    }
}

#[test]
fn mcp_events_name_the_server_and_outcome_only() {
    crate::keep_debug_callsites_enabled();
    let (h, fake) = setup();
    let logs = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(logs.reopen().unwrap())
        .finish();
    let id = tracing::subscriber::with_default(subscriber, || {
        let id = h.create_mcp_server(draft()).unwrap().id;
        h.set_tool_policy(id, 1, "private-tool", &allow()).unwrap();
        h.reset_tool_policy(id, 1, "private-tool", "new").unwrap();
        h.save_tool_list(id, 1, &[serde_json::json!({"name":"private-tool"})])
            .unwrap();
        h.set_enabled(id, true).unwrap();
        h.conn()
            .execute("UPDATE mcp_servers SET command='private-command'", [])
            .unwrap();
        assert!(h.launch_definition(id).is_err());
        let (digest, _) = review(&h);
        h.confirm(id, &digest).unwrap();
        fake.locked.store(true, SeqCst);
        assert!(h.launch_definition(id).is_err());
        fake.locked.store(false, SeqCst);
        fake.delete("mcp-mac-key").unwrap();
        assert!(h.launch_definition(id).is_err());
        h.conn()
            .execute("UPDATE mcp_servers SET secret_rev=x'00'", [])
            .unwrap();
        h.delete_mcp_server(id).unwrap();
        id
    });
    let log = std::fs::read_to_string(logs.path()).unwrap();
    let server = format!("server={id}");
    for (level, message, fields) in [
        ("INFO", "Saved MCP server", vec![server.as_str()]),
        (
            "INFO",
            "Set MCP tool policy",
            vec![&server, "policy=Allow", "read_only=true"],
        ),
        (
            "INFO",
            "Checked MCP tool policy against a changed definition",
            vec![&server, "policy=Ask"],
        ),
        ("DEBUG", "Saved MCP tool list", vec![&server, "tools=1"]),
        (
            "INFO",
            "Set MCP server enabled state",
            vec![&server, "enabled=true"],
        ),
        (
            "WARN",
            "MCP server signature does not match its settings",
            vec![&server],
        ),
        ("INFO", "Confirmed MCP server", vec![&server]),
        (
            "WARN",
            "MCP credential store operation failed",
            vec!["operation=\"read_key\"", "kind=\"unknown\""],
        ),
        ("WARN", "MCP signing key is missing", vec![]),
        (
            "WARN",
            "MCP credential reference is unreadable",
            vec![&server],
        ),
        ("INFO", "Removed MCP server", vec![&server]),
    ] {
        let line = log
            .lines()
            .find(|line| line.contains(message))
            .unwrap_or_else(|| panic!("missing {message:?} in {log}"));
        assert!(line.contains(level), "{line}");
        for field in fields {
            assert!(line.contains(field), "missing {field} in {line}");
        }
    }
    for private in [VALUE, "private-tool", "private-command", "uvx", "TOKEN"] {
        assert!(!log.contains(private), "{private} is in {log}");
    }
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
            .save_tool_list(original.id, 1, &[serde_json::json!({"name":"list"})])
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

#[test]
fn mcp_launch_ignores_only_cache_refresh() {
    let (hub, fake) = setup();
    let hub = Arc::new(hub);
    let server = hub.create_mcp_server(draft()).unwrap();
    let id = server.id;
    let other = hub.clone();
    *fake.on_read.lock().unwrap() = Some(Box::new(move || {
        other
            .save_tool_list(id, server.revision, &[serde_json::json!({"name":"fresh"})])
            .unwrap();
    }));
    hub.launch_definition(id).unwrap();
    let other = hub.clone();
    *fake.on_read.lock().unwrap() = Some(Box::new(move || {
        other.set_enabled(id, true).unwrap();
    }));
    assert!(hub.launch_definition(id).is_err());
}
