//! Keep the RAM #22 on the real agent loop, with the fake RAM measurement.
//! It's broken when it's opened, so the error line says the turn has started.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::disallowed_methods,
    reason = "a test may panic, lock directly and run one long scenario"
)]

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use strix::{
    agents::{AgentEngine, Provider, agent_loop},
    db,
    hub::Hub,
    memguard::{MemoryGuard, MemoryStatus},
};
use tokio_util::sync::CancellationToken;

/// The RAM hub of a virtual machine has 100 units, five of which are empty.
fn low_memory_hub() -> (Arc<Hub>, Arc<AtomicU64>) {
    let hub = Arc::new(Hub::new(
        db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    ));
    let free = Arc::new(AtomicU64::new(5));
    let read = free.clone();
    hub.guard_memory(MemoryGuard::new(Some(15), move || {
        Some(MemoryStatus {
            available: read.load(Ordering::SeqCst),
            total: 100,
        })
    }));
    (hub, free)
}

fn count(hub: &Hub, code: &str, part: &str) -> usize {
    hub.messages(code, 0)
        .unwrap()
        .iter()
        .filter(|m| m.body.contains(part))
        .count()
}

async fn wait_for(mut f: impl FnMut() -> bool) {
    for _ in 0..100 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("Timed out");
}

#[tokio::test]
async fn agent_turns_wait_for_memory() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, free) = low_memory_hub();
    let room = hub
        .create_room("", "Work", Some(dir.path().to_str().unwrap()), "auto")
        .unwrap();
    let id = hub
        .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
        .unwrap();
    let ct = CancellationToken::new();
    tokio::spawn(agent_loop(
        hub.clone(),
        AgentEngine {
            claude: None,
            antigravity: None,
            codex: None,
            claude_mcp: dir.path().join("mcp.json"),
            timeout: Duration::from_secs(30),
        },
        ct.clone(),
    ));
    hub.post_user(&room.code, "@Coder start").unwrap();
    // More than two beats of the agent circle.
    tokio::time::sleep(Duration::from_millis(4500)).await;
    assert_eq!(count(&hub, &room.code, "Available memory is low"), 1);
    assert_eq!(count(&hub, &room.code, "could not run"), 0);
    assert_eq!(
        hub.agents_with_work().unwrap(),
        vec![id],
        "The message should stay queued"
    );
    let member = |hub: &Hub| {
        hub.members(&room.code)
            .unwrap()
            .into_iter()
            .find(|m| m.id == id)
            .unwrap()
    };
    assert_eq!(member(&hub).status, "waiting");
    assert!(member(&hub).wake_error.is_none());

    free.store(50, Ordering::SeqCst);
    wait_for(|| count(&hub, &room.code, "could not run") == 1).await;
    assert_eq!(count(&hub, &room.code, "Available memory recovered"), 1);
    ct.cancel();
}
