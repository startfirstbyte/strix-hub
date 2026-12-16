#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::disallowed_methods,
    reason = "a test may panic, lock directly and run one long scenario"
)]

use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const HELP: &str = include_str!("fixtures/cli-help.txt");

fn cli(home: &std::path::Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_strix"));
    cmd.args(args)
        .env("STRIX_HOME", home)
        .env("STRIX_ISOLATED", "1")
        // A backtrace would change the error output.
        .env_remove("RUST_BACKTRACE")
        .env_remove("RUST_LIB_BACKTRACE");
    cmd
}

#[test]
fn help_usage_and_exit_codes() {
    let home = tempfile::tempdir().unwrap();
    for arg in ["help", "-h", "--help"] {
        let out = cli(home.path(), &[arg]).output().unwrap();
        assert_eq!(out.status.code(), Some(0));
        assert_eq!(out.stdout, HELP.as_bytes());
        assert!(out.stderr.is_empty());
    }
    for (args, usage, error) in [
        ("unknown", true, "Unknown command"),
        ("room new", true, "Unknown command"),
        ("show", true, "Unknown command"),
        ("serve --help", true, "Unknown command"),
        ("say r", true, "Unknown command"),
        ("room new --name", false, "Missing value for --name"),
        ("room new x --folder", false, "Missing value for --folder"),
        (
            "allow 1 invalid",
            false,
            "Usage: strix allow <id> [once|always|role] [--rule <rule>]",
        ),
        ("master r x", false, "invalid digit found in string"),
    ] {
        let out = cli(home.path(), &args.split_whitespace().collect::<Vec<_>>())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{args}");
        assert_eq!(
            out.stdout,
            if usage { HELP } else { "" }.as_bytes(),
            "{args}"
        );
        assert_eq!(
            String::from_utf8(out.stderr).unwrap(),
            format!("Error: {error}\n"),
            "{args}"
        );
    }
}

/// Answer the next request of `child` and return its request line and body.
fn answer(
    server: &TcpListener,
    child: &mut Child,
    args: &str,
    response: &str,
) -> (String, Vec<u8>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut stream = loop {
        match server.accept() {
            Ok((stream, _)) => break stream,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(
                    child.try_wait().unwrap().is_none() && Instant::now() < deadline,
                    "{args}"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => panic!("{e}"),
        }
    };
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(&stream);
    let mut request = String::new();
    reader.read_line(&mut request).unwrap();
    let mut line = String::new();
    let mut length = 0;
    loop {
        line.clear();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = n.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    std::io::Read::read_exact(&mut reader, &mut body).unwrap();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{response}",
        response.len()
    )
    .unwrap();
    (request, body)
}

#[test]
fn commands_use_the_expected_endpoint_and_print_the_hub_response() {
    let home = tempfile::tempdir().unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let port = server.local_addr().unwrap().port().to_string();
    for (args, method, path, response, expected) in [
        (
            "room new goal --auto --name Demo",
            "POST",
            "rooms",
            r#"{"code":"r","name":"Demo"}"#,
            "Created room r (Demo).\n",
        ),
        (
            "rooms",
            "GET",
            "rooms",
            r#"[{"code":"r","name":"Demo","project":null}]"#,
            "r  Demo  \n",
        ),
        (
            "show r",
            "GET",
            "rooms/r",
            r#"{"room":{"name":"Demo","mode":"auto"}}"#,
            "Demo (auto)\n",
        ),
        (
            "show labels",
            "GET",
            "rooms/labels",
            r#"{"room":{"name":"Demo","mode":"auto","flow":"labels"},"members":[
                {"id":1,"label":"Claude","status":"working","master":true,"labels":[{"name":"Code"},{"name":"Design"}]},
                {"id":2,"label":"Codex","status":"custom","labels":[]}]}"#,
            "Demo (auto, labels)\n  #1 Claude (Master)  labels: Code, Design  Working\n  #2 Codex  labels: none  custom\n",
        ),
        (
            "show roles",
            "GET",
            "rooms/roles",
            r#"{"room":{"name":"Demo","mode":"review","flow":"roles"},"members":[
                {"id":1,"label":"Claude","status":"waiting","role":"Coder"},
                {"id":2,"label":"Codex","asleep":true},
                {"id":3,"label":"Agy","status":"offline","labels":[{"name":"Code"}]}],
                "handoffs":[
                {"id":4,"status":"proposed","to_role":"Tester","brief":"Run it"},
                {"id":5,"status":"approved","from":"Coder","to_role":"Tester","brief":"Done"}]}"#,
            "Demo (review)\n  #1 Claude  vai: Coder  Waiting\n  #2 Codex  vai: none  sleeping (you can close the window)\n  #3 Agy  labels: Code  Disconnected\n  Pending approval #4: ? assigned to Tester: Run it\n",
        ),
        ("tasks r", "GET", "rooms/r/tasks", "[]", "No plans yet\n"),
        (
            "log r",
            "GET",
            "rooms/r/messages?after=0",
            r#"[{"id":2,"kind":"event","body":"Hello"}]"#,
            "#2 Hub: Hello\n",
        ),
        (
            "say r hello --there",
            "POST",
            "rooms/r/messages",
            r#"{"id":3}"#,
            "Posted to room #3\n",
        ),
        (
            "labels",
            "GET",
            "labels",
            r#"[{"id":1,"name":"Code","writes_code":true,"builtin":true},{"id":2,"name":"Docs","builtin":false}]"#,
            "#1 Code [Code]\n#2 Docs (custom)\n",
        ),
        ("label 2 none", "POST", "members/2/labels", "{}", "ok\n"),
        ("master r 2", "POST", "rooms/r/master", "{}", "ok\n"),
        ("role 2 quan-sat", "POST", "members/2/role", "{}", "ok\n"),
        ("remove 2", "POST", "members/2/remove", "{}", "ok\n"),
        ("writer r none", "POST", "rooms/r/writer", "{}", "ok\n"),
        ("approve 1", "POST", "handoffs/1", "{}", "ok\n"),
        ("decline 2", "POST", "handoffs/2", "{}", "ok\n"),
        (
            "perms r",
            "GET",
            "rooms/r/permissions",
            "[]",
            "No pending permission requests\n",
        ),
        (
            "perms pending",
            "GET",
            "rooms/pending/permissions",
            r#"[{"id":1,"status":"approved","command":"ls"},
                {"id":2,"status":"pending","from":"Claude","role":"Coder","command":"a && b","rule":"A\nB"},
                {"id":3,"status":"pending","command":"rm x","dangerous":true,"rule":"R"}]"#,
            "#2 Claude (Coder): a && b\n    rule: A, B\n#3 ? (no role assigned): rm x  [UNSAFE: allow once only]\n    rule: R\n",
        ),
        ("role 2 Coder", "POST", "members/2/role", "{}", "ok\n"),
        ("writer r 2", "POST", "rooms/r/writer", "{}", "ok\n"),
        ("deny 2", "POST", "permissions/2", "{}", "ok\n"),
        (
            "env r",
            "GET",
            "rooms/r/env",
            "{}",
            "Folder: (none)\nGit status unavailable (not a repository or the first poll is pending)\nAgents: 0 online / 0   Context: 0 / 0 tokens\n",
        ),
        (
            "allow 1 role --rule abc",
            "POST",
            "permissions/1",
            "{}",
            "ok\n",
        ),
        (
            "allow 1 --rule a role --rule b",
            "POST",
            "permissions/1",
            "{}",
            "ok\n",
        ),
        ("deny 1 no thanks", "POST", "permissions/1", "{}", "ok\n"),
        (
            "env r --refresh",
            "POST",
            "rooms/r/env/refresh",
            r#"{"agents_connected":1,"agents":2,"context":{"used":5,"budget":9}}"#,
            "Folder: (none)\nGit status unavailable (not a repository or the first poll is pending)\nAgents: 1 online / 2   Context: 5 / 9 tokens\n",
        ),
        (
            "pr r 1",
            "POST",
            "rooms/r/prs",
            r##"{"linked":"#1"}"##,
            "Tracking #1. The Hub will check its status on the next poll\n",
        ),
        (
            "files r",
            "GET",
            "rooms/r/files",
            r#"[{"id":1,"path":"a","bytes":4,"from":"A"}]"#,
            "#1  a  4 byte  A\n",
        ),
        (
            "canvas r",
            "GET",
            "rooms/r/canvas",
            r#"{"pages":[{"name":"p","boards":[{"file":"b"}]}]}"#,
            "p: b\n",
        ),
    ] {
        let mut child = cli(home.path(), &args.split_whitespace().collect::<Vec<_>>())
            .env("STRIX_PORT", &port)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let (line, body) = answer(&server, &mut child, args, response);
        assert_eq!(line, format!("{method} /api/{path} HTTP/1.1\r\n"), "{args}");
        let expected_body = match args {
            "room new goal --auto --name Demo" => {
                Some(serde_json::json!({"name":"Demo","mode":"auto","goal":"goal","folder":null}))
            }
            "say r hello --there" => Some(serde_json::json!({"text":"hello --there"})),
            "allow 1 role --rule abc" => {
                Some(serde_json::json!({"decision":"always_role","rule":"abc"}))
            }
            "allow 1 --rule a role --rule b" => {
                Some(serde_json::json!({"decision":"once","rule":"a"}))
            }
            "label 2 none" => Some(serde_json::json!({"label_ids":[]})),
            "master r 2" => Some(serde_json::json!({"member_id":2})),
            "role 2 quan-sat" => Some(serde_json::json!({"role":null})),
            "role 2 Coder" => Some(serde_json::json!({"role":"Coder"})),
            "writer r none" => Some(serde_json::json!({"member_id":null})),
            "writer r 2" => Some(serde_json::json!({"member_id":2})),
            "approve 1" => Some(serde_json::json!({"approve":true})),
            "decline 2" => Some(serde_json::json!({"approve":false})),
            "deny 1 no thanks" => Some(serde_json::json!({"decision":"deny","note":"no thanks"})),
            "deny 2" => Some(serde_json::json!({"decision":"deny","note":null})),
            "pr r 1" => Some(serde_json::json!({"pr":"1"})),
            _ => None,
        };
        if let Some(expected_body) = expected_body {
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
                expected_body
            );
        }
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{args}: {:?}", out.stderr);
        assert_eq!(out.stdout, expected.as_bytes(), "{args}");
        assert!(out.stderr.is_empty());
    }
}

#[test]
fn label_resolves_names_before_assigning_them() {
    let home = tempfile::tempdir().unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let port = server.local_addr().unwrap().port().to_string();
    let labels = r#"[{"id":1,"name":"Code"},{"id":7,"name":"Design review"}]"#;
    let spawn = |names: &str| {
        cli(home.path(), &["label", "2", names])
            .env("STRIX_PORT", &port)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };

    // Names ignore case, and a repeated label is sent once.
    let mut child = spawn("design review, Code,code");
    let (line, _) = answer(&server, &mut child, "label", labels);
    assert_eq!(line, "GET /api/labels HTTP/1.1\r\n");
    let (line, body) = answer(&server, &mut child, "label", "{}");
    assert_eq!(line, "POST /api/members/2/labels HTTP/1.1\r\n");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
        serde_json::json!({"label_ids":[7,1]})
    );
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"ok\n");

    // An unknown name stops before anything is assigned.
    let mut child = spawn("Code,Missing");
    answer(&server, &mut child, "label", labels);
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert_eq!(out.stderr, b"Error: Label \"Missing\" does not exist\n");
}

#[test]
fn default_and_explicit_serve_use_the_selected_home_and_port() {
    for args in [&[][..], &["serve"][..]] {
        let home = tempfile::tempdir().unwrap();
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
            .to_string();
        let mut hub = cli(home.path(), args)
            .env("STRIX_PORT", &port)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        let result = loop {
            if hub.try_wait().unwrap().is_some() || Instant::now() > deadline {
                break None;
            }
            std::thread::sleep(Duration::from_millis(100));
            let out = cli(home.path(), &["rooms"])
                .env("STRIX_PORT", &port)
                .output()
                .unwrap();
            if out.status.success() {
                break Some(out);
            }
        };
        let _ = hub.kill();
        hub.wait().unwrap();
        let out = result.expect("Hub did not start");
        assert!(out.stdout.is_empty() && out.stderr.is_empty());
    }
}
