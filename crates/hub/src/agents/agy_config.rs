use super::{AgentJob, Provider};
use crate::hub::Hub;
use crate::permissions::{MCP_CALL_BUDGET, TurnRule};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn ensure_object(value: &mut Value) -> &mut serde_json::Map<String, Value> {
    if !value.is_object() {
        *value = Value::Object(serde_json::Map::new());
    }
    match value {
        Value::Object(map) => map,
        _ => ensure_object(value),
    }
}

fn ensure_array(value: &mut Value) -> &mut Vec<Value> {
    if !value.is_array() {
        *value = Value::Array(Vec::new());
    }
    match value {
        Value::Array(list) => list,
        _ => ensure_array(value),
    }
}

/// Add the MCP server `strix` to the MCP configuration of Antigravity (if missing or
/// Return true if it is corrected.
pub(crate) fn merge_agy_mcp(cfg: &mut Value, port: u16, token: &str) -> bool {
    let want = json!({
        "serverUrl": format!("http://127.0.0.1:{port}/mcp"),
        "headers": {"Authorization": format!("Bearer {token}")},
        "disabled": false,
        // agy gives up on a silent call after 180 s by default.
        "timeoutSeconds": MCP_CALL_BUDGET.as_secs()
    });
    let servers = ensure_object(cfg)
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    let servers = ensure_object(servers);
    let cur = servers.get("strix");
    if cur.is_some_and(|c| {
        c["serverUrl"] == want["serverUrl"]
            && c["headers"] == want["headers"]
            && c["disabled"] == want["disabled"]
            && c["timeoutSeconds"] == want["timeoutSeconds"]
    }) {
        return false;
    }
    servers.insert("strix".into(), want);
    true
}

/// Allow the Strix tool to run without approval in the background of agy:
/// Add `mcp(strix/*)` to `permissions.allow`. Return true if you want to correct it.
pub(crate) fn merge_agy_permissions(cfg: &mut Value) -> bool {
    const RULE: &str = "mcp(strix/*)";
    let list = agy_allow_list(cfg);
    if list.iter().any(|r| r == RULE) {
        return false;
    }
    list.push(json!(RULE));
    true
}

/// The `permissions.allow` layer of the agy file settings; creating missing layers.
fn agy_allow_list(cfg: &mut Value) -> &mut Vec<Value> {
    let perms = ensure_object(cfg)
        .entry("permissions")
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    let allow = ensure_object(perms)
        .entry("allow")
        .or_insert_with(|| Value::Array(Vec::new()));
    ensure_array(allow)
}

/// Fix a user's JSON file: hold the `.strix-bak` copy for the first time, ignore if
/// file is not readable as JSON (with notes for example) so it doesn't corrupt it.
fn edit_json_file(path: &Path, edit: impl FnOnce(&mut Value) -> bool) -> Result<bool> {
    let mut v: Value = match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => json!({}),
        Ok(text) => serde_json::from_str(&text).with_context(|| {
            format!(
                "{} is not plain JSON. Add Strix manually from Connections",
                path.display()
            )
        })?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(e.into()),
    };
    if !edit(&mut v) {
        return Ok(false);
    }
    if path.exists() {
        let bak = path.with_extension("json.strix-bak");
        if !bak.exists() {
            std::fs::copy(path, &bak)?;
        }
    } else if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, serde_json::to_vec_pretty(&v)?)?;
    Ok(true)
}

/// Prepare Antigravity CLI for the open Strix agent: connect the MCP `strix` server and give
/// Allow its tools to turn in the background.
pub(crate) fn ensure_agy_config(home: &Path, port: u16, token: &str) -> Result<()> {
    let gemini = home.join(".gemini");
    if edit_json_file(&gemini.join("config").join("mcp_config.json"), |v| {
        merge_agy_mcp(v, port, token)
    })? {
        tracing::info!(target: super::LOG_TARGET, "Added the Strix MCP server to the Antigravity configuration");
    }
    if edit_json_file(
        &gemini.join("antigravity-cli").join("settings.json"),
        merge_agy_permissions,
    )? {
        tracing::info!(target: super::LOG_TARGET, "Allowed Strix tools in Antigravity CLI");
    }
    Ok(())
}

/// The Antigravity Strix rule has been written into settings.json for a spin.
pub(super) struct WrittenRule {
    id: i64,
    rule: String,
    once: bool,
    preexisting: bool,
}

/// Before the agy: write the browsed rules to `permissions.allow`.
/// I like it... point to the room, turn still.
pub(super) fn write_agy_rules(hub: &Hub, job: &AgentJob) -> Vec<WrittenRule> {
    let mut written = Vec::new();
    // The first "always" rule: the "once" rule matches the letter so it's already there and doesn't delete it.
    let mut rules: Vec<&TurnRule> = job
        .turn_rules
        .iter()
        .filter(|r| r.provider == Provider::Antigravity.app())
        .collect();
    rules.sort_by_key(|r| r.scope == "once");
    let mut reported = false;
    for tr in rules {
        match add_agy_rule(&tr.rule) {
            Ok(preexisting) => written.push(record_written_rule(hub, tr, preexisting)),
            Err(e) => {
                tracing::warn!(target: super::LOG_TARGET, rule_id = tr.id, %e, "Could not write rule");
                if !reported {
                    reported = true;
                    report_rule_failure(hub, job, tr.id, &e);
                }
            }
        }
    }
    written
}

fn record_written_rule(hub: &Hub, tr: &TurnRule, preexisting: bool) -> WrittenRule {
    // The pre-recorded rules of Strix kept the pre-existing flags intact.
    let (stored, preexisting) = if tr.written {
        (None, tr.preexisting)
    } else {
        (Some(preexisting), preexisting)
    };
    if let Err(e) = hub.set_rule_written(tr.id, true, stored) {
        tracing::warn!(target: super::LOG_TARGET, rule_id = tr.id, %e, "Could not record rule");
    }
    WrittenRule {
        id: tr.id,
        rule: tr.rule.clone(),
        once: tr.scope == "once",
        preexisting,
    }
}

fn report_rule_failure(hub: &Hub, job: &AgentJob, rule_id: i64, e: &anyhow::Error) {
    if let Err(error) = hub.agent_event(
        job.member_id,
        &format!(
            "Could not add the permission rule for {} to the Antigravity configuration: {e}",
            job.label
        ),
    ) {
        tracing::warn!(target: super::LOG_TARGET, rule_id, %error, "Could not record rule failure event");
    }
}

/// After the turn (all branches exit): remove the "once" rule written by Strix, then mark
/// The one-time rule was used when the turn started. The "always" rule holds.
pub(super) fn release_turn_rules(
    hub: &Hub,
    job: &AgentJob,
    written: &[WrittenRule],
    started: bool,
) {
    for w in written.iter().filter(|w| w.once) {
        if !w.preexisting
            && let Err(e) = remove_agy_rule(&w.rule)
        {
            // Keep written=1 for the next start to clear.
            tracing::warn!(target: super::LOG_TARGET, rule_id = w.id, %e, "Could not remove rule");
            continue;
        }
        record_rule_removal(hub, w.id);
    }
    if started {
        use_up_once_rules(hub, job);
    }
}

fn record_rule_removal(hub: &Hub, rule_id: i64) {
    if let Err(e) = hub.set_rule_written(rule_id, false, None) {
        tracing::warn!(target: super::LOG_TARGET, rule_id, %e, "Could not record rule removal");
    }
}

fn use_up_once_rules(hub: &Hub, job: &AgentJob) {
    let once: Vec<i64> = job
        .turn_rules
        .iter()
        .filter(|r| r.scope == "once")
        .map(|r| r.id)
        .collect();
    if !once.is_empty()
        && let Err(e) = hub.mark_once_used(&once)
    {
        tracing::warn!(target: super::LOG_TARGET, "{}: could not mark the rule as used: {e}", job.label);
    }
}

/// Calculation for the read-write-write file settings of agy: the agy turns run in parallel.
static AGY_SETTINGS_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// File settings commonly used by Antigravity CLI (`~/.gemini/antigravity-cli/settings.json`).
fn agy_settings_path() -> Result<PathBuf> {
    let home = dirs::home_dir().context("Could not find the home directory")?;
    Ok(home
        .join(".gemini")
        .join("antigravity-cli")
        .join("settings.json"))
}

/// Add the `rule` rule to the `permissions.allow` of Antigravity.
/// It's already available before (not deleted after).
pub(crate) fn add_agy_rule(rule: &str) -> Result<bool> {
    add_agy_rule_at(&agy_settings_path()?, rule)
}

/// Rate all the elements by `rule` from `permissions.allow` of Antigravity.
pub(crate) fn remove_agy_rule(rule: &str) -> Result<()> {
    remove_agy_rule_at(&agy_settings_path()?, rule)
}

pub(super) fn add_agy_rule_at(path: &Path, rule: &str) -> Result<bool> {
    let rule = rule.trim();
    if rule.is_empty() {
        bail!("Rule is empty");
    }
    let _lock = crate::lock_or_recover(&AGY_SETTINGS_LOCK, "agy_settings");
    let mut preexisting = false;
    edit_json_file(path, |cfg| {
        let list = agy_allow_list(cfg);
        if list.iter().any(|r| r == rule) {
            preexisting = true;
            return false;
        }
        list.push(json!(rule));
        true
    })?;
    Ok(preexisting)
}

pub(super) fn remove_agy_rule_at(path: &Path, rule: &str) -> Result<()> {
    let rule = rule.trim();
    if rule.is_empty() {
        return Ok(());
    }
    let _lock = crate::lock_or_recover(&AGY_SETTINGS_LOCK, "agy_settings");
    edit_json_file(path, |cfg| {
        let Some(list) = cfg
            .pointer_mut("/permissions/allow")
            .and_then(Value::as_array_mut)
        else {
            return false;
        };
        let before = list.len();
        list.retain(|r| r != rule);
        list.len() != before
    })?;
    Ok(())
}

/// When the Hub starts: Remove the remaining "once" rules of Antigravity from the file
/// The pre-available rule (`preexisting`) remains the same.
pub(crate) fn cleanup_once_agy_rules(hub: &Hub) {
    let rules = match hub.written_once_agy_rules() {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(target: super::LOG_TARGET, "Could not read leftover Antigravity rules: {e}");
            return;
        }
    };
    for r in rules {
        cleanup_once_rule(hub, &r);
    }
}

fn cleanup_once_rule(hub: &Hub, r: &TurnRule) {
    // The interrupted process may already have used its grant. Consume it
    // before clearing the recovery marker, even for preexisting settings.
    if let Err(e) = hub.mark_once_used(&[r.id]) {
        tracing::warn!(target: super::LOG_TARGET, "Could not retire Antigravity grant {}: {e}", r.id);
    }
    if !r.preexisting
        && let Err(e) = remove_agy_rule(&r.rule)
    {
        // Keep written=1 for the next start to clear.
        tracing::warn!(target: super::LOG_TARGET, rule_id = r.id, %e, "Could not remove leftover Antigravity rule");
        return;
    }
    record_rule_removal(hub, r.id);
}
