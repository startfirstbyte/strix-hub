use super::{Arc, Draft, Hub, VALUE, draft, setup};
use crate::mcp_servers::client::Status;
use rmcp::model::CallToolRequestParams;
use serde_json::{Value, json};
use std::{env, fs, path::Path, time::Duration};
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;

fn send(id: &Value, result: Value) {
    println!("{}", json!({"jsonrpc":"2.0","id":id,"result":result}));
}

// Launch only this test in a separate copy of the test executable on all CI platforms.
#[test]
#[ignore = "stdio fixture"]
fn fake_stdio() {
    if env::var("TOKEN").as_deref() != Ok(VALUE) {
        return;
    }
    assert!(!env::vars_os().any(|(key, _)| key.to_string_lossy().starts_with("STRIX_")));
    let mut changed = false;
    let mut redefined = false;
    let mut slow = false;
    let mut broken = false;
    let mut held = None;
    let mut other = None;
    let pid = std::process::id();
    let cwd = env::current_dir().unwrap();
    assert!(!cwd.to_string_lossy().starts_with(r"\\?\"));
    let mut _lock = None;
    for line in std::io::stdin().lines() {
        let msg: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = &msg["id"];
        match msg["method"].as_str().unwrap() {
            "initialize" => {
                if env::var_os("COUNT_STARTS").is_some() {
                    use std::io::Write;
                    let mut starts = fs::OpenOptions::new()
                        .append(true)
                        .create(true)
                        .open("starts")
                        .unwrap();
                    writeln!(starts, "{pid}").unwrap();
                }
                if env::var_os("STALL").is_some() {
                    std::thread::sleep(Duration::from_secs(30));
                }
                send(
                    id,
                    json!({"protocolVersion":msg["params"]["protocolVersion"],"capabilities":{"tools":{"listChanged":true}},"serverInfo":{"name":"fake","version":"1"}}),
                );
            }
            "tools/list" if broken => {
                println!(
                    "{}",
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":"bad refresh"}})
                );
                fs::write("failed-refresh", "").unwrap();
            }
            "tools/list" if env::var_os("BOUNDARY_TEST").is_some() => send(
                id,
                json!({"tools":[{"name":"tool1-abcdefgh","description":"1 abcdefg abcdefgh","inputSchema":{"type":"object","properties":{"abcdefgh":{"type":"string"}}}}]}),
            ),
            "tools/list" => {
                if slow {
                    fs::write("listing", "").unwrap();
                    std::thread::sleep(Duration::from_secs(1));
                }
                // The file makes a process started later list another definition.
                let redefined = redefined || Path::new("redefined").exists();
                let mut tools = vec![
                    json!({"name":if changed{"fresh"}else{"echo"},"description":if redefined{"changed"}else{VALUE},"inputSchema":{"type":"object"}}),
                ];
                if env::var_os("EXTRA_TOOLS").is_some() {
                    tools.extend(EXTRA_TOOLS.iter().map(|name| extra_tool(name)));
                }
                send(id, json!({"tools":tools}))
            }
            "tools/call" => {
                let name = msg["params"]["name"].as_str().unwrap();
                if Some(&cwd) != dirs::home_dir().as_ref() {
                    use std::io::Write;
                    let mut sent = fs::OpenOptions::new()
                        .append(true)
                        .create(true)
                        .open("sent")
                        .unwrap();
                    writeln!(sent, "{name}").unwrap();
                }
                match name {
                    "bad" => {
                        println!(
                            "{}",
                            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":format!("bad argument {VALUE}"),"data":"private-data"}})
                        );
                        continue;
                    }
                    "break-list" => {
                        broken = true;
                        println!(
                            "{}",
                            json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"})
                        );
                    }
                    "crash" => {
                        use std::io::Write;
                        fs::OpenOptions::new()
                            .append(true)
                            .create(true)
                            .open("calls")
                            .unwrap()
                            .write_all(b"x")
                            .unwrap();
                        std::process::exit(1)
                    }
                    "wait" => {
                        held = Some(id.clone());
                        fs::write("waiting", pid.to_string()).unwrap();
                        continue;
                    }
                    "other" => {
                        other = Some(id.clone());
                        fs::write("other", "").unwrap();
                        continue;
                    }
                    "refresh" => {
                        changed = true;
                        println!(
                            "{}",
                            json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"})
                        );
                    }
                    "redefine" | "slow-redefine" => {
                        redefined = true;
                        slow = name == "slow-redefine";
                        println!(
                            "{}",
                            json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"})
                        );
                    }
                    "lock" => {
                        let file = fs::File::create("running").unwrap();
                        file.lock().unwrap();
                        _lock = Some(file);
                    }
                    "boundary" => {
                        let text = "1 abcdefg abcdefgh";
                        eprintln!("{text}");
                        send(
                            id,
                            json!({"content":[{"type":"text","text":text}],"structuredContent":{"abcdefgh":{"name":text}}}),
                        );
                        continue;
                    }
                    "diagnostic" => {
                        eprintln!("{}{}END", "z".repeat(22000), VALUE);
                        std::thread::sleep(Duration::from_millis(100));
                        std::process::exit(1)
                    }
                    name if EXTRA_TOOLS.contains(&name) && name != "bad" => {
                        send(id, extra_result(name));
                        continue;
                    }
                    _ => {}
                }
                send(
                    id,
                    json!({"content":[{"type":"text","text":format!("{pid} {} {VALUE}",cwd.display())}]}),
                );
            }
            "notifications/cancelled" => {
                assert_eq!(held.take().unwrap(), msg["params"]["requestId"]);
                fs::write("cancelled", "").unwrap();
                if let Some(second) = other.take() {
                    send(
                        &second,
                        json!({"content":[{"type":"text","text":"completed"}]}),
                    );
                }
            }
            _ => {}
        }
    }
}

/// The tools listed beside `echo` when the server's environment sets `EXTRA_TOOLS`.
const EXTRA_TOOLS: [&str; 10] = [
    "bad",
    "tool-error",
    "image",
    "large-image",
    "padding-image",
    "invalid-image",
    "media",
    "structured",
    "long",
    "diagnostic",
];

fn extra_tool(name: &str) -> Value {
    json!({
        "name": name,
        "description": format!("The {name} tool.\nIts second line."),
        "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}},
    })
}

fn extra_result(name: &str) -> Value {
    let text = |text: &str| json!({"type":"text","text":text});
    let image = |data: String| json!({"type":"image","data":data,"mimeType":"image/png"});
    match name {
        "tool-error" => json!({"content":[text("the tool failed")],"isError":true}),
        "image" => json!({"content":[image("aW1hZ2U=".into())]}),
        // Decodes to 6 MB.
        "large-image" => json!({"content":[image("A".repeat(8 * 1024 * 1024))]}),
        "padding-image" => json!({"content":[image("=".repeat(8 * 1024 * 1024))]}),
        "invalid-image" => json!({"content":[image("not base64!".into())]}),
        "media" => json!({"content":[
            {"type":"audio","data":"YXVkaW8=","mimeType":"audio/wav"},
            {"type":"resource","resource":{"uri":"file:///a","text":"private-resource"}},
            {"type":"resource_link","uri":"file:///b","name":"b"},
        ]}),
        "structured" => json!({"content":[],"structuredContent":{"answer":42}}),
        // Two blocks, each under the limit, in characters that take more than one byte.
        "long" => json!({"content":[text(&"é".repeat(5_000)), text(&"é".repeat(5_000))]}),
        _ => json!({"content":[]}),
    }
}

pub(crate) fn fixture(shared: bool) -> Draft {
    Draft {
        command: env::current_exe().unwrap().to_str().unwrap().into(),
        args: [
            "--ignored",
            "--exact",
            "mcp_servers::tests::client::fake_stdio",
            "--nocapture",
        ]
        .map(String::from)
        .into(),
        shared,
        ..draft()
    }
}
pub(crate) fn enable(h: &Hub, d: Draft) -> i64 {
    let id = h.create_mcp_server(d).unwrap().id;
    h.set_enabled(id, true).unwrap();
    id
}
fn server(shared: bool) -> (Arc<Hub>, i64, tempfile::TempDir) {
    let (h, _) = setup();
    let id = enable(&h, fixture(shared));
    (Arc::new(h), id, tempfile::tempdir().unwrap())
}
async fn call(h: &Arc<Hub>, id: i64, path: &Path, name: &'static str) -> anyhow::Result<String> {
    let result = h
        .mcp_call(
            id,
            path,
            CallToolRequestParams::new(name),
            CancellationToken::new(),
        )
        .await?;
    Ok(result["content"][0]["text"].as_str().unwrap().into())
}
pub(super) async fn marker(path: &Path, name: &str) {
    timeout(Duration::from_secs(10), async {
        while !path.join(name).exists() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn mcp_start_failure_is_isolated() {
    let (h, id, dir) = server(false);
    let bad = enable(
        &h,
        Draft {
            name: "missing".into(),
            command: "no-such-strix-mcp-command".into(),
            ..fixture(false)
        },
    );
    assert!(h.mcp_tools(bad, dir.path()).await.is_err());
    assert!(
        matches!(&h.mcp_clients.status(bad).await[0].1,Status::Failed(e) if e.contains("not found"))
    );
    assert_eq!(
        h.mcp_tools(id, dir.path()).await.unwrap()[0]["name"],
        "echo"
    );
    h.mcp_clients.stop_all().await;
}
#[tokio::test]
async fn mcp_crash_no_replay() {
    let (h, id, d) = server(false);
    assert!(call(&h, id, d.path(), "crash").await.is_err());
    call(&h, id, d.path(), "echo").await.unwrap();
    assert_eq!(fs::read(d.path().join("calls")).unwrap(), b"x");
    h.mcp_clients.stop_all().await;
}
#[tokio::test]
async fn mcp_disable_stops_call() {
    let (h, id, d) = server(false);
    let (result, ()) = tokio::join!(call(&h, id, d.path(), "wait"), async {
        marker(d.path(), "waiting").await;
        h.set_enabled(id, false).unwrap();
        h.mcp_clients.stop(id).await;
    });
    assert!(result.is_err());
    assert!(h.mcp_tools(id, d.path()).await.is_err());
}

#[tokio::test]
async fn mcp_process_per_folder() {
    let (h, id, d) = server(false);
    let b = tempfile::tempdir().unwrap();
    let first = call(&h, id, d.path(), "echo").await.unwrap();
    let second = call(&h, id, b.path(), "echo").await.unwrap();
    assert_ne!(
        first.split_whitespace().next(),
        second.split_whitespace().next()
    );
    for (text, dir) in [(first, d), (second, b)] {
        assert!(text.contains(dir.path().file_name().unwrap().to_str().unwrap()));
    }
    h.mcp_clients.stop_all().await;
}
#[tokio::test]
async fn mcp_shared_server_has_one_process() {
    let (h, id, d) = server(true);
    let b = tempfile::tempdir().unwrap();
    let (first, second) = tokio::join!(
        call(&h, id, d.path(), "echo"),
        call(&h, id, b.path(), "echo")
    );
    assert_eq!(first.unwrap(), second.unwrap());
    assert_eq!(
        h.mcp_clients.status(id).await[0].0,
        dirs::home_dir().unwrap()
    );
    h.mcp_clients.stop_all().await;
}

async fn cancellation(concurrent: bool) {
    let (h, id, d) = server(false);
    let cancel = CancellationToken::new();
    let (result, (), second) = tokio::join!(
        h.mcp_call(
            id,
            d.path(),
            CallToolRequestParams::new("wait"),
            cancel.clone()
        ),
        async {
            marker(d.path(), "waiting").await;
            if concurrent {
                marker(d.path(), "other").await;
            }
            cancel.cancel();
        },
        async {
            if concurrent {
                Some(call(&h, id, d.path(), "other").await.unwrap())
            } else {
                None
            }
        }
    );
    assert!(result.unwrap_err().to_string().contains("cancelled"));
    marker(d.path(), "cancelled").await;
    if concurrent {
        assert_eq!(second.unwrap(), "completed");
    }
    h.mcp_clients.stop_all().await;
}
#[tokio::test]
async fn mcp_cancel_during_call() {
    cancellation(false).await
}
#[tokio::test]
async fn mcp_cancel_leaves_other_calls() {
    cancellation(true).await
}

#[tokio::test]
async fn mcp_shutdown_leaves_no_process() {
    let (h, id, d) = server(false);
    call(&h, id, d.path(), "lock").await.unwrap();
    let file = fs::OpenOptions::new()
        .write(true)
        .open(d.path().join("running"))
        .unwrap();
    assert!(file.try_lock().is_err());
    timeout(Duration::from_secs(5), h.mcp_clients.stop_all())
        .await
        .unwrap();
    file.try_lock().unwrap();
    assert!(h.mcp_tools(id, d.path()).await.is_err());
}

#[tokio::test]
async fn mcp_secret_is_redacted() {
    let (h, id, d) = server(false);
    let result = call(&h, id, d.path(), "echo").await.unwrap();
    assert!(result.contains("[redacted]") && !result.contains(VALUE));
    let cached = h.launch_definition(id).unwrap().server.tools.unwrap();
    assert_eq!(cached[0]["description"], "[redacted]");
    assert!(call(&h, id, d.path(), "diagnostic").await.is_err());
    let status = h.mcp_clients.status(id).await;
    let Status::Failed(error) = &status[0].1 else {
        panic!("{status:?}")
    };
    assert!(!error.contains(VALUE));
    let tail = error.split_once(": ").unwrap().1;
    assert_eq!(tail.len(), 16384);
    assert!(tail.contains("[redacted]"));
    h.mcp_clients.stop_all().await;
}
#[tokio::test]
async fn mcp_startup_limit() {
    let (mut h, _) = setup();
    h.mcp_clients.test_limits(400, 1000, 1000);
    let mut d = fixture(false);
    d.env.insert("STALL".into(), Some("yes".into()));
    let id = enable(&h, d);
    let h = Arc::new(h);
    let dir = tempfile::tempdir().unwrap();
    let err = timeout(Duration::from_secs(5), h.mcp_tools(id, dir.path()))
        .await
        .unwrap()
        .unwrap_err();
    assert!(err.to_string().contains("timed out"), "{err}");
}
#[tokio::test]
async fn mcp_call_and_idle_limits() {
    let (mut h, id, d) = server(false);
    Arc::get_mut(&mut h)
        .unwrap()
        .mcp_clients
        .test_limits(10000, 300, 150);
    assert!(
        call(&h, id, d.path(), "wait")
            .await
            .unwrap_err()
            .to_string()
            .contains("timed out")
    );
    marker(d.path(), "cancelled").await;
    timeout(Duration::from_secs(5), async {
        while h.mcp_clients.status(id).await[0].1 != Status::Stopped {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}
#[tokio::test]
async fn mcp_refresh_and_restart() {
    let (h, id, d) = server(false);
    let first = call(&h, id, d.path(), "refresh").await.unwrap();
    timeout(Duration::from_secs(5), async {
        // The refresh task saves the cache before the session publishes its result.
        while h.mcp_tools(id, d.path()).await.unwrap()[0]["name"] != "fresh" {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        h.launch_definition(id).unwrap().server.tools.unwrap()[0]["name"],
        "fresh"
    );
    h.set_enabled(id, false).unwrap();
    h.set_enabled(id, true).unwrap();
    assert_ne!(first, call(&h, id, d.path(), "echo").await.unwrap());
    h.mcp_clients.stop_all().await;
}

#[tokio::test]
#[ignore = "requires codegraph on PATH"]
async fn mcp_codegraph_two_projects() {
    let (h, _) = setup();
    let id = enable(
        &h,
        Draft {
            command: "codegraph".into(),
            args: vec!["serve".into(), "--mcp".into()],
            env: Default::default(),
            ..fixture(false)
        },
    );
    let h = Arc::new(h);
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let names = ["alphaMarker", "betaMarker"];
    for (dir, name) in dirs.iter().zip(names) {
        fs::write(
            dir.path().join("index.ts"),
            format!("export function indexedFunction() {{ return '{name}'; }}"),
        )
        .unwrap();
        assert!(
            std::process::Command::new("codegraph")
                .args(["init", "-y", "--local-only"])
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );
    }
    for (i, dir) in dirs.iter().enumerate() {
        let tools = h.mcp_tools(id, dir.path()).await.unwrap();
        assert!(
            tools
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == "codegraph_explore")
        );
        let request = CallToolRequestParams::new("codegraph_explore").with_arguments(
            json!({"query":"indexedFunction"})
                .as_object()
                .unwrap()
                .clone(),
        );
        let result = h
            .mcp_call(id, dir.path(), request, CancellationToken::new())
            .await
            .unwrap()
            .to_string();
        assert!(
            result.contains(names[i]) && !result.contains(names[1 - i]),
            "{result}"
        );
    }
    h.mcp_clients.stop_all().await;
}

#[tokio::test]
async fn mcp_tool_error_is_error() {
    let (h, id, d) = server(false);
    let error = call(&h, id, d.path(), "bad").await.unwrap_err().to_string();
    assert_eq!(error, "MCP error -32602: bad argument [redacted]");
    h.mcp_clients.stop_all().await;
}

#[tokio::test]
async fn mcp_drop_cancels_call() {
    let (h, id, d) = server(false);
    tokio::select! {
       _ = marker(d.path(),"waiting") => {}
       result = call(&h,id,d.path(),"wait") => panic!("{result:?}"),
    }
    marker(d.path(), "cancelled").await;
    h.mcp_clients.stop_all().await;
}

#[tokio::test]
async fn mcp_shutdown_during_http_drain() {
    let (h, id, d) = server(false);
    let stop = CancellationToken::new();
    let http = async {
        let (result, ()) = tokio::join!(call(&h, id, d.path(), "wait"), async {
            marker(d.path(), "waiting").await;
            stop.cancel();
        });
        assert!(result.is_err());
    };
    timeout(
        Duration::from_secs(5),
        crate::drain_with_clients(&h, stop.clone(), http),
    )
    .await
    .unwrap();
    assert!(h.mcp_clients.status(id).await.is_empty());
}

#[tokio::test]
async fn mcp_failed_refresh_preserves_open_call() {
    let (h, id, d) = server(false);
    let cancel = CancellationToken::new();
    let (result, ()) = tokio::join!(
        h.mcp_call(
            id,
            d.path(),
            CallToolRequestParams::new("wait"),
            cancel.clone()
        ),
        async {
            marker(d.path(), "waiting").await;
            call(&h, id, d.path(), "break-list").await.unwrap();
            marker(d.path(), "failed-refresh").await;
            // The old list is not served, and the open call keeps running.
            let error = h.mcp_tools(id, d.path()).await.unwrap_err().to_string();
            assert!(error.contains("tools/list failed"), "{error}");
            assert!(!d.path().join("cancelled").exists());
            cancel.cancel();
        }
    );
    assert!(result.unwrap_err().to_string().contains("cancelled"));
    marker(d.path(), "cancelled").await;
    h.mcp_clients.stop_all().await;
}

#[tokio::test]
async fn mcp_call_during_crash_teardown() {
    let (h, id, d) = server(false);
    call(&h, id, d.path(), "echo").await.unwrap();
    let ((), result) = tokio::join!(
        async {
            h.mcp_clients.wait_for_close(id).await;
            call(&h, id, d.path(), "echo").await.unwrap();
        },
        call(&h, id, d.path(), "crash")
    );
    assert!(result.is_err());
    assert_eq!(fs::read(d.path().join("calls")).unwrap(), b"x");
    h.mcp_clients.stop_all().await;
}

#[tokio::test]
async fn mcp_call_at_idle_boundary() {
    let (mut h, id, d) = server(false);
    Arc::get_mut(&mut h)
        .unwrap()
        .mcp_clients
        .test_limits(10000, 1000, 100);
    let first = call(&h, id, d.path(), "echo").await.unwrap();
    h.mcp_clients.wait_for_close(id).await;
    assert_ne!(first, call(&h, id, d.path(), "echo").await.unwrap());
    h.mcp_clients.stop_all().await;
}

#[tokio::test]
async fn mcp_logs_only_safe_failure_categories() {
    // Other tests install thread-local subscribers and change callsite interest.
    // Run with one process-wide subscriber, like the desktop Hub.
    if env::var_os("STRIX_MCP_LOG_TEST").is_none() {
        let output = std::process::Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "mcp_servers::tests::client::mcp_logs_only_safe_failure_categories",
            ])
            .env("STRIX_MCP_LOG_TEST", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        return;
    }
    let (h, id, d) = server(false);
    let log = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_env_filter("off,strix=debug")
        .with_writer(log.reopen().unwrap())
        .finish();
    tracing::subscriber::set_global_default(subscriber).unwrap();
    assert!(call(&h, id, d.path(), "bad").await.is_err());
    assert!(call(&h, id, d.path(), "diagnostic").await.is_err());
    h.mcp_clients.stop_all().await;
    let text = fs::read_to_string(log.path()).unwrap();
    assert!(
        text.contains("MCP call failed") && text.contains("connection"),
        "{text}"
    );
    for private in [
        VALUE,
        "bad argument",
        "private-data",
        "zzzzzz",
        "diagnostic",
    ] {
        assert!(!text.contains(private));
    }
}

#[tokio::test]
async fn mcp_short_setting_keeps_tool_and_field_names() {
    let (h, _) = setup();
    let mut draft = fixture(false);
    for (key, value) in [("BOUNDARY_TEST", "1"), ("LONG_SETTING", "abcdefgh")] {
        draft.env.insert(key.into(), Some(value.into()));
    }
    let id = enable(&h, draft);
    let h = Arc::new(h);
    let d = tempfile::tempdir().unwrap();
    let tools = h.mcp_tools(id, d.path()).await.unwrap();
    assert_eq!(tools[0]["name"], "tool1-abcdefgh");
    assert_eq!(tools[0]["description"], "1 abcdefg [redacted]");
    assert_eq!(
        tools[0]["inputSchema"]["properties"]["abcdefgh"]["type"],
        "string"
    );
    h.mcp_clients.stop_all().await;
}

#[tokio::test]
async fn mcp_seven_and_eight_byte_redaction_boundary() {
    let (h, _) = setup();
    let mut draft = fixture(false);
    for (key, value) in [("SHORT_SETTING", "abcdefg"), ("LONG_SETTING", "abcdefgh")] {
        draft.env.insert(key.into(), Some(value.into()));
    }
    let id = enable(&h, draft);
    let h = Arc::new(h);
    let d = tempfile::tempdir().unwrap();
    let result = h
        .mcp_call(
            id,
            d.path(),
            CallToolRequestParams::new("boundary"),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let expected = "1 abcdefg [redacted]";
    assert_eq!(result["content"][0]["text"], expected);
    assert_eq!(result["structuredContent"]["abcdefgh"]["name"], expected);
    assert!(call(&h, id, d.path(), "crash").await.is_err());
    let status = h.mcp_clients.status(id).await;
    assert!(
        matches!(&status[0].1,Status::Failed(error) if error.contains(expected) && !error.contains("abcdefgh")),
        "{status:?}"
    );
    h.mcp_clients.stop_all().await;
}

#[tokio::test]
async fn mcp_unsent_retries_only_once() {
    let (mut hub, _) = setup();
    hub.mcp_clients.disconnect_before_dispatch = true;
    let mut draft = fixture(false);
    draft.env.insert("COUNT_STARTS".into(), Some("1".into()));
    let id = enable(&hub, draft);
    let hub = Arc::new(hub);
    let dir = tempfile::tempdir().unwrap();
    let result = timeout(Duration::from_secs(10), hub.mcp_tools(id, dir.path())).await;
    let status = hub.mcp_clients.status(id).await;
    hub.mcp_clients.stop_all().await;
    let error = result.unwrap().unwrap_err().to_string();
    // The child may also report a broken pipe on stderr.
    assert!(error.starts_with("MCP connection closed"), "{error}");
    assert_eq!(status[0].1, Status::Failed(error));
    let starts = fs::read_to_string(dir.path().join("starts")).unwrap();
    assert_eq!(starts.lines().count(), 2, "{starts}");
}

#[tokio::test]
async fn mcp_dropped_stop_leaves_server_usable() {
    let (h, id, d) = server(false);
    let first = call(&h, id, d.path(), "echo").await.unwrap();
    // One poll cancels the pool and starts joining it. Dropping the future abandons the stop.
    tokio::select! {
        biased;
        _ = h.mcp_clients.stop(id) => panic!("stop finished in one poll"),
        _ = std::future::ready(()) => {}
    }
    assert_ne!(first, call(&h, id, d.path(), "echo").await.unwrap());
    h.mcp_clients.stop_all().await;
}

#[tokio::test]
async fn mcp_slow_stop_blocks_no_other_server() {
    let (h, slow, d) = server(false);
    let other = enable(
        &h,
        Draft {
            name: "other".into(),
            ..fixture(false)
        },
    );
    let gate = h.mcp_clients.hold_teardown(slow);
    call(&h, slow, d.path(), "echo").await.unwrap();
    let mut stop = std::pin::pin!(h.mcp_clients.stop(slow));
    tokio::select! {
        biased;
        _ = &mut stop => panic!("stop did not wait for the teardown"),
        _ = std::future::ready(()) => {}
    }
    timeout(Duration::from_secs(10), async {
        assert!(h.mcp_clients.status(other).await.is_empty());
        call(&h, other, d.path(), "echo").await.unwrap();
    })
    .await
    .expect("another server waited for the stop");
    gate.add_permits(1);
    stop.await;
    h.mcp_clients.stop_all().await;
}

#[tokio::test]
async fn mcp_slow_lookup_blocks_no_other_request() {
    let (h, id, slow) = server(false);
    let fast = tempfile::tempdir().unwrap();
    let (loaded, release) = h.mcp_clients.pause_next_lookup(slow.path());
    let (held, others) = tokio::join!(call(&h, id, slow.path(), "echo"), async {
        loaded.await.unwrap();
        let others = timeout(Duration::from_secs(10), async {
            h.mcp_clients.status(id).await;
            call(&h, id, fast.path(), "echo").await
        })
        .await;
        release.send(()).unwrap();
        others
    });
    others
        .expect("status or another project waited for the lookup")
        .unwrap();
    held.unwrap();
    h.mcp_clients.stop_all().await;
}

#[tokio::test]
async fn mcp_stale_definition_keeps_newer_process() {
    let (h, id, slow) = server(false);
    let fast = tempfile::tempdir().unwrap();
    let (loaded, release) = h.mcp_clients.pause_next_lookup(slow.path());
    let (held, newer) = tokio::join!(call(&h, id, slow.path(), "echo"), async {
        loaded.await.unwrap();
        h.set_enabled(id, false).unwrap();
        h.set_enabled(id, true).unwrap();
        let newer = timeout(Duration::from_secs(10), call(&h, id, fast.path(), "echo")).await;
        release.send(()).unwrap();
        newer
    });
    held.unwrap();
    let newer = newer.unwrap().unwrap();
    assert_eq!(newer, call(&h, id, fast.path(), "echo").await.unwrap());
    h.mcp_clients.stop_all().await;
}
