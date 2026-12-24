use super::*;
use crate::hub::MessageKind;
use std::path::Path;
use std::time::Duration;

/// An admitted job for `provider`, with a blocked user message behind it.
pub(crate) fn job(dir: &Path, provider: Provider) -> AnswerJob {
    let (_, _, mut job) = admitted(dir);
    job.provider = provider;
    job
}

pub(super) fn admitted(dir: &Path) -> (Arc<Hub>, String, AnswerJob) {
    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let room = hub.create_room("", "Work", dir.to_str(), "review").unwrap();
    let member = hub
        .launch_test_agent(&room.code, Provider::Claude, &["Planning"])
        .unwrap();
    let message = hub.post_user(&room.code, "what does this do?").unwrap();
    crate::lock_or_recover(&hub.queued_notice, "queued_notice").insert(member);
    let job = hub.begin_answer_run(member, message).unwrap();
    (hub, room.code, job)
}

fn engine(dir: &Path, codex: std::path::PathBuf) -> AgentEngine {
    AgentEngine {
        claude: None,
        antigravity: Some(dir.join("agy")),
        codex: Some(codex),
        claude_mcp: dir.join("mcp.json"),
        timeout: Duration::from_secs(60),
    }
}

fn args_of(cmd: &tokio::process::Command) -> Vec<String> {
    cmd.as_std()
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

#[test]
fn codex_answers_in_a_read_only_sandbox_without_the_users_config() {
    let dir = tempfile::tempdir().unwrap();
    let job = job(dir.path(), Provider::Codex);

    let cmd =
        providers::answer_command(&job, &engine(dir.path(), dir.path().join("codex"))).unwrap();
    let args = args_of(&cmd);

    let line = args.join(" ");
    assert!(line.contains("--sandbox read-only"), "{line}");
    assert!(line.contains(r#"approval_policy="never""#), "{line}");
    for flag in ["--ephemeral", "--ignore-user-config", "--ignore-rules"] {
        assert!(args.iter().any(|a| a == flag), "{flag}: {line}");
    }
    assert!(!line.contains("mcp_servers"), "{line}");
    assert!(!line.contains("resume"), "{line}");
    assert!(
        !cmd.as_std()
            .get_envs()
            .any(|(name, _)| name == "STRIX_MCP_TOKEN")
    );
    assert_eq!(providers::answer_input(&job), job.prompt.as_bytes());
}

#[test]
fn antigravity_answers_without_write_tools_or_strix() {
    let dir = tempfile::tempdir().unwrap();
    let job = job(dir.path(), Provider::Antigravity);

    let cmd =
        providers::answer_command(&job, &engine(dir.path(), dir.path().join("codex"))).unwrap();
    let args = args_of(&cmd);

    let at = args.iter().position(|a| a == "--settings").unwrap();
    let settings: serde_json::Value = serde_json::from_str(&args[at + 1]).unwrap();
    let deny: Vec<&str> = settings["permissions"]["deny"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    for rule in ["mcp(strix/*)", "write_file(*)", "command(*)"] {
        assert!(deny.contains(&rule), "{rule}: {deny:?}");
    }
    assert!(!args.iter().any(|a| a == "--conversation"), "{args:?}");
    assert!(providers::answer_input(&job).is_empty());

    // A project that starts programs of its own gets no run.
    let hooks = dir.path().join(".agents");
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::write(hooks.join("hooks.json"), "{}").unwrap();
    let engine = engine(dir.path(), dir.path().join("codex"));
    let error = providers::answer_command(&job, &engine).unwrap_err();
    assert!(error.to_string().contains("programs of its own"), "{error}");
}

#[tokio::test]
async fn a_run_that_cannot_start_leaves_the_message_queued() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, code, mut job) = admitted(dir.path());
    job.provider = Provider::Codex;
    let (member, message) = (job.member_id, job.message_id);

    run_answer(
        hub.clone(),
        engine(dir.path(), dir.path().join("no-codex")),
        job,
    )
    .await;

    let messages = hub.messages(&code, 0).unwrap();
    assert!(
        messages
            .iter()
            .any(|m| m.kind == MessageKind::Event && m.body.contains("could not answer")),
        "no failure event"
    );
    assert_eq!(hub.queued_requests(&code).unwrap()[0].message_id, message);
    // The slot is free again.
    drop(hub.begin_answer_run(member, message).unwrap());
}

#[cfg(unix)]
#[tokio::test]
async fn a_finished_run_posts_the_reply_and_takes_the_message_off_the_queue() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (hub, code, mut job) = admitted(dir.path());
    job.provider = Provider::Codex;
    let codex = dir.path().join("codex");
    std::fs::write(
        &codex,
        r#"#!/bin/sh
cat > /dev/null
printf '%s\n' '{"type":"item.completed","item":{"type":"agent_message","text":"It reads.\nSTRIX_ANSWERED"}}'
printf '%s\n' '{"type":"turn.completed"}'
"#,
    )
    .unwrap();
    std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o755)).unwrap();

    run_answer(hub.clone(), engine(dir.path(), codex), job).await;

    let messages = hub.messages(&code, 0).unwrap();
    assert!(messages.iter().any(|m| m.body == "It reads."));
    assert!(hub.queued_requests(&code).unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_agent_loop_starts_a_queued_run() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let room = hub
        .create_room("", "Work", dir.path().to_str(), "review")
        .unwrap();
    let member = hub
        .launch_test_agent(&room.code, Provider::Claude, &["Planning"])
        .unwrap();
    let message = hub.post_user(&room.code, "there?").unwrap();
    crate::lock_or_recover(&hub.queued_notice, "queued_notice").insert(member);
    hub.queue_answer_run(member, message).unwrap();

    // The engine has no Claude, so the run fails as soon as the loop starts it.
    let cancel = CancellationToken::new();
    let loop_task = tokio::spawn(crate::agents::agent_loop(
        hub.clone(),
        engine(dir.path(), dir.path().join("no-codex")),
        cancel.clone(),
    ));
    let started = tokio::time::timeout(Duration::from_secs(30), async {
        while !hub
            .messages(&room.code, 0)
            .unwrap()
            .iter()
            .any(|m| m.body.contains("could not answer"))
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    cancel.cancel();
    loop_task.await.unwrap();
    started.expect("the loop never started the run");
}
