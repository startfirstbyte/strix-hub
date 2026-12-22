use std::{sync::Arc, time::Duration};

use tokio_util::sync::CancellationToken;

use crate::hub::Hub;

const CLEANUP_EVERY: Duration = Duration::from_secs(6 * 3600);

/// Clean up the old boot data every six hours.
pub(crate) async fn cleanup_loop(hub: Arc<Hub>, ct: CancellationToken) {
    let mut tick = tokio::time::interval(CLEANUP_EVERY);
    loop {
        tokio::select! {
            _ = ct.cancelled() => break,
            _ = tick.tick() => match hub.run_blocking(|h| h.sweep_old_data()).await {
                Ok((0, 0)) => {}
                Ok((requests, inbox)) => tracing::info!(
                    "Pruned {requests} old permission requests and {inbox} delivered inbox entries"
                ),
                Err(e) => tracing::warn!("Could not prune old data: {e}"),
            },
        }
    }
}
