use std::{sync::Arc, time::Duration};

use tokio_util::sync::CancellationToken;

use crate::hub::Hub;

const CLEANUP_EVERY: Duration = Duration::from_secs(6 * 3600);

/// Dọn dữ liệu cũ lúc khởi động rồi mỗi 6 giờ.
pub async fn cleanup_loop(hub: Arc<Hub>, ct: CancellationToken) {
    let mut tick = tokio::time::interval(CLEANUP_EVERY);
    loop {
        tokio::select! {
            _ = ct.cancelled() => break,
            _ = tick.tick() => match hub.sweep_old_data() {
                Ok((0, 0)) => {}
                Ok((requests, inbox)) => tracing::info!(
                    "dọn dữ liệu cũ: {requests} yêu cầu quyền, {inbox} dòng inbox đã giao"
                ),
                Err(e) => tracing::warn!("dọn dữ liệu cũ: {e}"),
            },
        }
    }
}
