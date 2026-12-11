//! Sổ các lần Claude Code đang chờ người dùng quyết định một thẻ quyền giữa lượt
//! (`hub_permission` → `ask_permission_in_turn`).
//!
//! Thứ tự khóa của cả `permissions`: khóa kết nối DB (`Hub::conn`) trước, sổ này sau. Sổ
//! này chỉ giữ khóa của chính nó trong thời gian ngắn, không bao giờ lấy kết nối DB (hay
//! `await`) khi đang giữ khóa, nên không có vòng chờ nhau.

use std::collections::HashMap;
use std::sync::Mutex;

use tokio::sync::watch;

use super::PromptOutcome;

/// Nơi `decide_permission` gửi quyết định cho lượt đang chờ một thẻ quyền.
pub(crate) type PromptWaiter = watch::Sender<Option<PromptOutcome>>;

/// Nơi lượt đang chờ nhận quyết định.
pub(crate) type PromptReceiver = watch::Receiver<Option<PromptOutcome>>;

/// Kết quả một lần chờ hết hạn (`PromptWaits::expire`).
pub(crate) enum Expiry {
    /// Không còn mục cho thẻ: `decide_permission` vừa lấy nó (quyết định sắp tới) hoặc lượt
    /// đã bị bỏ (`drop_member`). Trả lại nơi nhận để chờ nốt; nơi gửi bị bỏ thì nó báo lỗi ngay.
    Claimed(PromptReceiver),
    /// Còn lần chờ khác cùng thẻ: thẻ phải mở tiếp cho họ.
    Others,
    /// Đây là lần chờ cuối: mục đã được gỡ, không còn ai chờ thẻ.
    Last,
}

#[derive(Default)]
pub(crate) struct PromptWaits {
    /// id thẻ → (thành viên, nơi gửi quyết định). Nhiều lần gọi `hub_permission` cùng thẻ
    /// (gộp qua `add_requests`) dùng chung một nơi gửi, mỗi lần có một nơi nhận riêng.
    map: Mutex<HashMap<i64, (i64, PromptWaiter)>>,
}

impl PromptWaits {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<i64, (i64, PromptWaiter)>> {
        self.map.lock().expect("prompt_waits")
    }

    /// Đăng ký một lần chờ thẻ `id` của thành viên `member_id`. Gọi khi còn giữ kết nối DB
    /// đã ghi thẻ, để quyết định không lọt vào khoảng giữa lúc thẻ hiện ra và lúc đăng ký.
    pub(crate) fn subscribe(&self, id: i64, member_id: i64) -> PromptReceiver {
        self.map()
            .entry(id)
            .or_insert_with(|| (member_id, watch::channel(None).0))
            .1
            .subscribe()
    }

    /// Thẻ `id` còn lượt đang chờ (chưa bỏ cuộc) không. Chỉ xem, không lấy.
    pub(crate) fn has_live_waiter(&self, id: i64) -> bool {
        self.map()
            .get(&id)
            .is_some_and(|(_, tx)| tx.receiver_count() > 0)
    }

    /// Lấy nơi gửi của thẻ `id` nếu còn lượt đang chờ nó; mục bị gỡ khỏi sổ. Lấy rồi thì
    /// lần chờ đó không tự đóng thẻ khi hết hạn nữa mà chờ quyết định này (`expire`).
    pub(crate) fn claim(&self, id: i64) -> Option<PromptWaiter> {
        match self.map().remove(&id) {
            Some((_, tx)) if tx.receiver_count() > 0 => Some(tx),
            _ => None,
        }
    }

    /// Một lần chờ hết hạn: gỡ đăng ký của nó (bỏ `rx` ngay trong khóa) rồi báo còn ai khác
    /// chờ thẻ không. Chỉ lần chờ cuối được đóng thẻ.
    pub(crate) fn expire(&self, id: i64, rx: PromptReceiver) -> Expiry {
        let mut map = self.map();
        let Some((_, tx)) = map.get(&id) else {
            return Expiry::Claimed(rx);
        };
        drop(rx);
        if tx.receiver_count() == 0 {
            map.remove(&id);
            Expiry::Last
        } else {
            Expiry::Others
        }
    }

    /// Vòng agent báo lượt của `member_id` đã xong: bỏ mọi lần chờ của nó. Nơi gửi bị bỏ nên
    /// các lần gọi còn treo nhận lỗi và trả "chưa duyệt"; quyết định đến sau đó đi đường
    /// đánh thức agent.
    pub(crate) fn drop_member(&self, member_id: i64) {
        self.map().retain(|_, (m, _)| *m != member_id);
    }

    #[cfg(test)]
    pub(crate) fn receivers(&self, id: i64) -> usize {
        self.map().get(&id).map_or(0, |(_, tx)| tx.receiver_count())
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.map().is_empty()
    }
}
