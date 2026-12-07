//! Canh RAM (#22) trên hai vòng chạy thật, với số đo RAM giả. Không mở CLI nào: lượt
//! được mở thì hỏng ngay (thiếu lệnh), nên dòng báo lỗi cho biết lượt đã bắt đầu.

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
    runner::{EngineConfig, run_loop},
};
use tokio_util::sync::CancellationToken;

/// Hub canh RAM của một máy giả có 100 đơn vị, đang còn trống 5.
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
    panic!("hết thời gian chờ");
}

#[tokio::test]
async fn agent_turns_wait_for_memory() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, free) = low_memory_hub();
    let room = hub
        .create_room("", "việc", Some(dir.path().to_str().unwrap()), "auto")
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
            claude_mcp: dir.path().join("mcp.json"),
            timeout: Duration::from_secs(30),
        },
        ct.clone(),
    ));
    hub.post_user(&room.code, "@Coder làm đi").unwrap();
    // Hơn hai nhịp của vòng agent.
    tokio::time::sleep(Duration::from_millis(4500)).await;
    assert_eq!(count(&hub, &room.code, "Máy còn ít RAM"), 1);
    assert_eq!(count(&hub, &room.code, "chưa chạy được"), 0);
    assert_eq!(hub.agents_with_work().unwrap(), vec![id], "tin vẫn chờ");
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
    wait_for(|| count(&hub, &room.code, "chưa chạy được") == 1).await;
    assert_eq!(count(&hub, &room.code, "RAM đã hồi"), 1);
    ct.cancel();
}

#[tokio::test]
async fn secretary_turns_wait_for_memory() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, free) = low_memory_hub();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    hub.enable_secretary(tx);
    let room = hub.create_room("", "việc thử", None, "review").unwrap();
    let mut cfg = EngineConfig::new(
        dir.path().join("khong-co-claude"),
        dir.path().join("mcp.json"),
    );
    cfg.debounce = Duration::from_millis(50);
    let ct = CancellationToken::new();
    tokio::spawn(run_loop(hub.clone(), cfg, rx, ct.clone()));
    hub.ask(&room.code, "tóm tắt giúp mình").unwrap();
    tokio::time::sleep(Duration::from_millis(4500)).await;
    assert_eq!(count(&hub, &room.code, "Máy còn ít RAM"), 1);
    assert_eq!(count(&hub, &room.code, "Thư ký chưa chạy được"), 0);

    // Yêu cầu không bị mất: RAM hồi là thư ký chạy.
    free.store(50, Ordering::SeqCst);
    wait_for(|| count(&hub, &room.code, "Thư ký chưa chạy được") == 1).await;
    assert_eq!(count(&hub, &room.code, "RAM đã hồi"), 1);
    ct.cancel();
}
