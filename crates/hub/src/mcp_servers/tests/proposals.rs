use super::gate::Session;
use crate::agents::TurnAccess;
use crate::mcp_servers::{McpProposalNotFound, Proposal, ProposalDraft};
use crate::permissions::DenialCapture;
use anyhow::Result;
use std::time::Duration;

fn draft() -> ProposalDraft {
    ProposalDraft {
        name: "playwright".into(),
        command: "npx".into(),
        args: vec!["-y".into(), "@playwright/mcp@latest".into()],
        env_names: vec!["API_TOKEN".into()],
        shared: true,
        reason: "To check the UI in a real browser.".into(),
    }
}

/// A writer in a running turn, in a Hub that already has the server `blender`.
fn session() -> Session {
    Session::serving(super::draft(), |_| {})
}

async fn propose(s: &Session, draft: ProposalDraft) -> Result<String> {
    s.hub.propose_mcp_server(&s.key, draft).await
}

fn pending(s: &Session) -> Vec<Proposal> {
    s.hub.list_mcp_proposals().unwrap()
}

fn count(s: &Session, sql: &str) -> i64 {
    s.hub.conn().query_row(sql, [], |row| row.get(0)).unwrap()
}

fn events(s: &Session) -> Vec<String> {
    s.hub
        .conn()
        .prepare("SELECT body FROM messages WHERE kind='event' AND body LIKE '%MCP server%'")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn assert_nothing_written(s: &Session) {
    assert!(pending(s).is_empty());
    assert!(events(s).is_empty());
    assert_eq!(count(s, "SELECT count(*) FROM mcp_servers"), 1);
}

#[tokio::test]
async fn a_read_only_turn_saves_a_proposal_that_the_room_sees_by_name_only() {
    let s = session();
    s.set_access(TurnAccess::Read);
    let logs = DenialCapture::start();

    let reply = propose(&s, draft()).await.unwrap();

    assert_eq!(
        reply,
        "MCP server playwright saved as a proposal. Nothing runs until the user adds it in Connections. Tell the user in your reply."
    );
    let label: String = s
        .hub
        .conn()
        .query_row("SELECT label FROM members WHERE id=?", [s.member], |r| {
            r.get(0)
        })
        .unwrap();
    let proposals = pending(&s);
    let [saved] = proposals.as_slice() else {
        panic!("expected one proposal");
    };
    assert_eq!(saved.name, "playwright");
    assert_eq!(saved.command, "npx");
    assert_eq!(saved.args, ["-y", "@playwright/mcp@latest"]);
    assert_eq!(saved.env_names, ["API_TOKEN"]);
    assert!(saved.shared);
    assert_eq!(saved.reason, "To check the UI in a real browser.");
    assert_eq!(saved.proposed_by, label);
    assert_eq!(
        events(&s),
        [format!(
            "{label} proposed the MCP server playwright. Review it in Connections."
        )]
    );
    let log = logs.text();
    assert!(log.contains("Saved MCP server proposal"), "{log}");
    assert!(log.contains("server=playwright"), "{log}");
    for private in ["npx", "@playwright/mcp", "real browser", "API_TOKEN"] {
        assert!(!log.contains(private), "{log}");
    }
}

#[tokio::test]
async fn each_refused_proposal_says_why_and_writes_nothing() {
    type Change = Box<dyn Fn(&mut ProposalDraft)>;
    fn change(change: impl Fn(&mut ProposalDraft) + 'static) -> Change {
        Box::new(change)
    }
    let s = session();
    let mut cases: Vec<(Change, &str)> = vec![
        (change(|d| d.name = "blender".into()), "already exists"),
        (change(|d| d.command = "  ".into()), "Missing MCP command"),
        (
            change(|d| d.command = "x".repeat(1025)),
            "command is longer than 1024",
        ),
        (
            change(|d| d.args = vec![String::new(); 65]),
            "at most 64 arguments",
        ),
        (
            change(|d| d.args = vec!["x".repeat(4097)]),
            "argument is longer than 4096",
        ),
        (
            change(|d| d.env_names = (0..33).map(|i| format!("V{i}")).collect()),
            "at most 32 environment names",
        ),
        (
            change(|d| d.env_names = vec!["A".into(), "A".into()]),
            "A appears more than once",
        ),
        (
            change(|d| d.env_names = vec!["A".repeat(129)]),
            "name is longer than 128",
        ),
        (change(|d| d.reason = String::new()), "Give a reason"),
        (change(|d| d.reason = "   ".into()), "Give a reason"),
        (
            change(|d| d.reason = "é".repeat(501)),
            "reason is longer than 500",
        ),
    ];
    for name in ["", "strix", "Upper", "a b", "bad.name", "a\u{200B}"] {
        cases.push((
            change(move |d| d.name = name.into()),
            "Invalid MCP server name",
        ));
    }
    let long = "x".repeat(33);
    cases.push((
        change(move |d| d.name.clone_from(&long)),
        "Invalid MCP server name",
    ));
    for name in ["", "1A", "A=private-value", "STRIX_KEY", "A\u{FEFF}", "A\n"] {
        cases.push((
            change(move |d| d.env_names = vec![name.into()]),
            "Invalid MCP environment name",
        ));
    }
    // A control character, a bidirectional control, a zero-width character, a line separator and an
    // invisible tag character.
    for (hidden, code) in [
        ('\0', "U+0000"),
        ('\t', "U+0009"),
        ('\n', "U+000A"),
        ('\r', "U+000D"),
        ('\u{1B}', "U+001B"),
        ('\u{202E}', "U+202E"),
        ('\u{200B}', "U+200B"),
        ('\u{2028}', "U+2028"),
        ('\u{E0041}', "U+E0041"),
    ] {
        let value = format!("private{hidden}value");
        let (command, arg, reason) = (value.clone(), value.clone(), value);
        cases.push((change(move |d| d.command.clone_from(&command)), code));
        cases.push((change(move |d| d.args = vec![arg.clone()]), code));
        cases.push((change(move |d| d.reason.clone_from(&reason)), code));
    }

    for (change, expected) in &cases {
        let mut draft = draft();
        change(&mut draft);
        let error = propose(&s, draft).await.unwrap_err().to_string();
        assert!(error.contains(expected), "{expected}: {error}");
        assert!(!error.contains("private"), "{error}");
    }

    assert_nothing_written(&s);
}

#[tokio::test]
async fn the_largest_allowed_proposal_is_saved() {
    let s = session();
    let draft = ProposalDraft {
        name: "a".repeat(32),
        command: "é".repeat(1024),
        args: vec!["é".repeat(4096); 64],
        env_names: (0..32).map(|i| format!("V{i:0>127}")).collect(),
        shared: false,
        reason: "é".repeat(500),
    };
    propose(&s, draft).await.unwrap();
    assert_eq!(pending(&s).len(), 1);
}

#[tokio::test]
async fn a_name_waits_once_and_at_most_twenty_proposals_wait() {
    let s = session();
    propose(&s, draft()).await.unwrap();
    let error = propose(&s, draft()).await.unwrap_err().to_string();
    assert!(
        error.contains("A proposal for the MCP server playwright already waits"),
        "{error}"
    );
    let numbered = |number: usize| ProposalDraft {
        name: format!("server-{number}"),
        ..draft()
    };
    for number in 1..20 {
        propose(&s, numbered(number)).await.unwrap();
    }
    let error = propose(&s, numbered(20)).await.unwrap_err().to_string();
    assert!(error.contains("20 MCP server proposals"), "{error}");
    assert_eq!(pending(&s).len(), 20);
    assert_eq!(events(&s).len(), 20);
}

#[tokio::test]
async fn only_a_member_in_a_running_turn_proposes() {
    let s = session();
    let unknown = s.hub.propose_mcp_server("mk_unknown", draft()).await;
    assert!(unknown.is_err());

    for tokens in [&s.hub.agent_runs, &s.hub.turn_exits] {
        tokens.lock().unwrap().remove(&s.member);
    }
    let error = propose(&s, draft()).await.unwrap_err().to_string();

    assert_eq!(error, "Turn ended");
    assert_nothing_written(&s);
}

#[tokio::test]
async fn proposing_starts_no_process_and_creates_no_server() {
    let s = session();
    let marker = s.folder.path().join("started");
    let path = marker.to_str().unwrap();
    let (command, args) = if cfg!(windows) {
        ("cmd", ["/C".into(), format!("type nul > \"{path}\"")])
    } else {
        ("sh", ["-c".into(), format!("touch '{path}'")])
    };

    let proposal = ProposalDraft {
        command: command.into(),
        args: args.into(),
        ..draft()
    };
    propose(&s, proposal).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;

    assert!(!marker.exists());
    assert!(s.hub.mcp_clients.is_empty().await);
    assert_eq!(count(&s, "SELECT count(*) FROM mcp_servers"), 1);
    assert_eq!(count(&s, "SELECT count(*) FROM mcp_secret_garbage"), 0);
}

#[tokio::test]
async fn a_dismissed_proposal_is_gone_and_its_id_is_not_used_again() {
    let s = session();
    propose(&s, draft()).await.unwrap();
    let first = pending(&s)[0].id;
    let logs = DenialCapture::start();

    s.hub.dismiss_mcp_proposal(first).unwrap();

    assert!(pending(&s).is_empty());
    assert!(logs.text().contains("Dismissed MCP server proposal"));
    let again = s.hub.dismiss_mcp_proposal(first).unwrap_err();
    assert!(again.is::<McpProposalNotFound>());
    propose(&s, draft()).await.unwrap();
    assert!(pending(&s)[0].id > first);
}
