use std::{sync::Arc, time::Duration};

use anyhow::Result;
use tokio_util::sync::CancellationToken;

use super::dispatch::{dispatch_and_report, recheck_gates};
use crate::{harness, hub::Hub};

/// Apply the deadlines of harness gates and permission requests.
pub(crate) async fn gate_timeout_loop(hub: Arc<Hub>, ct: CancellationToken) {
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = ct.cancelled() => break,
            _ = tick.tick() => {
                let hub = hub.clone();
                let checks = move || {
                    if let Err(error) = hub.expire_overdue_permissions() {
                        tracing::warn!(%error, "Could not expire permission requests");
                    }
                    check_waiting_rooms(&hub)
                };
                match tokio::task::spawn_blocking(checks).await {
                    Ok(Ok(())) => {}
                    Ok(Err(_)) => tracing::warn!("Could not recheck waiting harness gates"),
                    Err(_) => tracing::warn!("Harness timeout check did not finish"),
                }
            }
        }
    }
}

pub(super) fn check_waiting_rooms(hub: &Hub) -> Result<()> {
    let rooms = harness::waiting_rooms(&hub.conn())?;
    for room in rooms {
        if check_room(hub, room).is_err() {
            tracing::warn!(room, "Could not recheck room harness gates");
        }
    }
    Ok(())
}

fn check_room(hub: &Hub, room: i64) -> Result<()> {
    let woken = {
        let conn = hub.conn();
        let tx = conn.unchecked_transaction()?;
        let woken = if recheck_gates(&tx, room)? {
            dispatch_and_report(&tx, room)?
        } else {
            Vec::new()
        };
        tx.commit()?;
        woken
    };
    if !woken.is_empty() {
        hub.wake(&woken);
    }
    Ok(())
}
