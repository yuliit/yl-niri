//! 通知栈：只保存可见条目与到期时间，不碰任何 IO。
//!
//! 到期判定用 `std::time::Instant`，因此在任何平台都能单测；真正的计时精度
//! 由主循环的轮询间隔决定，通知场景不需要毫秒级精度。

use std::time::{Duration, Instant};

/// 最多同时显示几条，超出的先挤掉最旧的一条。
pub const MAX_VISIBLE: usize = 4;

/// 一条通知。
#[derive(Clone, Debug)]
pub struct Notification {
    pub id: u32,
    /// 发送方应用名，画在卡片顶部。
    pub app: String,
    pub title: String,
    pub body: String,
    pub created: Instant,
    /// 存活时长；`None` 表示不自动消失。
    pub ttl: Option<Duration>,
}

impl Notification {
    /// 到期时刻。
    pub fn expires_at(&self) -> Option<Instant> {
        self.ttl.map(|ttl| self.created + ttl)
    }

    /// 是否已到期。
    pub fn is_expired(&self, now: Instant) -> bool {
        self.expires_at().map_or(false, |at| now >= at)
    }
}

/// 把毫秒数转成存活时长；0 表示不自动消失。
fn ttl_of(ttl_ms: u32) -> Option<Duration> {
    match ttl_ms {
        0 => None,
        ms => Some(Duration::from_millis(u64::from(ms))),
    }
}

/// 通知栈。
#[derive(Debug, Default)]
pub struct Stack {
    items: Vec<Notification>,
    next_id: u32,
    /// 因为超出可见上限而被挤掉的 id，等待主循环广播关闭信号。
    evicted: Vec<u32>,
}

impl Stack {
    /// 压入一条通知，返回它的 id。
    ///
    /// `ttl_ms` 为 0 时视为「不自动消失」，与 freedesktop 通知规范的
    /// `expire_timeout = 0` 语义对齐。
    pub fn push(
        &mut self,
        app: impl Into<String>,
        title: impl Into<String>,
        body: impl Into<String>,
        ttl_ms: u32,
    ) -> u32 {
        self.next_id += 1;
        let id = self.next_id;
        self.insert(Notification {
            id,
            app: app.into(),
            title: title.into(),
            body: body.into(),
            created: Instant::now(),
            ttl: ttl_of(ttl_ms),
        });
        id
    }

    /// 用总线给的 id 压入通知。
    ///
    /// `replaces` 非 0 且命中现有条目时原地替换内容并重置计时，返回原 id，
    /// 这是 freedesktop 规范里「同一应用更新同一条通知」的语义。
    pub fn push_with_id(
        &mut self,
        id: u32,
        replaces: u32,
        app: impl Into<String>,
        title: impl Into<String>,
        body: impl Into<String>,
        ttl_ms: u32,
    ) -> u32 {
        if replaces != 0 {
            if let Some(item) = self
                .items
                .iter_mut()
                .find(|item| item.id == replaces)
            {
                item.app = app.into();
                item.title = title.into();
                item.body = body.into();
                item.created = Instant::now();
                item.ttl = ttl_of(ttl_ms);
                return replaces;
            }
        }
        self.next_id = self.next_id.max(id);
        self.insert(Notification {
            id,
            app: app.into(),
            title: title.into(),
            body: body.into(),
            created: Instant::now(),
            ttl: ttl_of(ttl_ms),
        });
        id
    }

    fn insert(&mut self, item: Notification) {
        while self.items.len() >= MAX_VISIBLE {
            self.evicted.push(self.items.remove(0).id);
        }
        self.items.push(item);
    }

    /// 取走因超出上限而被挤掉的 id。
    pub fn take_evicted(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.evicted)
    }

    /// 移除指定 id，返回是否有变化。
    pub fn remove(&mut self, id: u32) -> bool {
        self.evicted.retain(|pending| *pending != id);
        let before = self.items.len();
        self.items.retain(|item| item.id != id);
        self.items.len() != before
    }

    /// 移除已到期的条目，返回是否有变化。
    #[cfg(test)]
    pub fn expire(&mut self, now: Instant) -> bool {
        !self.expire_ids(now).is_empty()
    }

    /// 移除已到期的条目，返回它们的 id，供广播 `NotificationClosed`。
    pub fn expire_ids(&mut self, now: Instant) -> Vec<u32> {
        let mut expired = Vec::new();
        let mut alive = Vec::new();
        for item in self.items.drain(..) {
            match item.is_expired(now) {
                true => expired.push(item.id),
                false => alive.push(item),
            }
        }
        self.items = alive;
        expired
    }

    /// 取走全部通知，返回它们的 id。
    pub fn take_all(&mut self) -> Vec<u32> {
        self.evicted.clear();
        self.items.drain(..).map(|item| item.id).collect()
    }

    /// 距离下一条通知到期还有多久；没有限期条目时返回 `None`。
    pub fn time_to_expiry(&self, now: Instant) -> Option<Duration> {
        self.items
            .iter()
            .filter_map(|item| item.expires_at())
            .map(|at| at.saturating_duration_since(now))
            .min()
    }

    pub fn items(&self) -> &[Notification] {
        &self.items
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 重绘判定用的内容指纹，不含创建时刻。
    pub fn signature(&self) -> Vec<(u32, String, String, String)> {
        self.items
            .iter()
            .map(|item| {
                (
                    item.id,
                    item.app.clone(),
                    item.title.clone(),
                    item.body.clone(),
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_assigns_increasing_ids() {
        let mut stack = Stack::default();
        let first = stack.push("app", "标题", "正文", 0);
        let second = stack.push("app", "标题", "正文", 0);
        assert_eq!(second, first + 1);
        assert_eq!(stack.items().len(), 2);
    }

    #[test]
    fn over_capacity_drops_oldest() {
        let mut stack = Stack::default();
        for index in 0..MAX_VISIBLE + 2 {
            stack.push("app", format!("第 {index} 条"), "", 0);
        }
        assert_eq!(stack.items().len(), MAX_VISIBLE);
        assert_eq!(stack.items()[0].title, "第 2 条");
    }

    #[test]
    fn zero_ttl_never_expires() {
        let mut stack = Stack::default();
        stack.push("app", "标题", "", 0);
        assert_eq!(stack.time_to_expiry(Instant::now()), None);
        assert!(!stack.expire(Instant::now()));
    }

    #[test]
    fn expired_items_are_dropped() {
        let mut stack = Stack::default();
        stack.push("app", "标题", "", 1_000);
        let later = Instant::now() + Duration::from_millis(2_000);
        assert!(stack.expire(later));
        assert!(stack.is_empty());
    }

    #[test]
    fn time_to_expiry_picks_earliest() {
        let mut stack = Stack::default();
        stack.push("app", "慢", "", 5_000);
        stack.push("app", "快", "", 1_000);
        let now = Instant::now();
        let wait = stack.time_to_expiry(now).expect("有限期条目");
        assert!(wait <= Duration::from_millis(1_000));
    }

    #[test]
    fn signature_tracks_content() {
        let mut stack = Stack::default();
        stack.push("app", "标题", "正文", 0);
        let before = stack.signature();
        stack.push("app", "标题", "正文", 0);
        assert_ne!(before, stack.signature());
    }

    #[test]
    fn replaces_reuses_the_same_card() {
        let mut stack = Stack::default();
        let id = stack.push_with_id(4, 0, "app", "旧标题", "旧正文", 0);
        assert_eq!(stack.items().len(), 1);
        let replaced = stack.push_with_id(9, 4, "app", "新标题", "新正文", 0);
        assert_eq!(replaced, id);
        assert_eq!(stack.items().len(), 1);
        assert_eq!(stack.items()[0].title, "新标题");
    }

    #[test]
    fn replaces_miss_falls_back_to_new_card() {
        let mut stack = Stack::default();
        stack.push_with_id(4, 0, "app", "标题", "", 0);
        let id = stack.push_with_id(5, 99, "app", "另一条", "", 0);
        assert_eq!(id, 5);
        assert_eq!(stack.items().len(), 2);
    }

    #[test]
    fn expire_ids_lists_removed_items() {
        let mut stack = Stack::default();
        stack.push("app", "短期", "", 1_000);
        stack.push("app", "永久", "", 0);
        let later = Instant::now() + Duration::from_millis(2_000);
        let expired = stack.expire_ids(later);
        assert_eq!(expired.len(), 1);
        assert_eq!(stack.items().len(), 1);
        assert_eq!(stack.items()[0].title, "永久");
    }

    #[test]
    fn remove_by_id() {
        let mut stack = Stack::default();
        let id = stack.push("app", "标题", "", 0);
        assert!(stack.remove(id));
        assert!(stack.is_empty());
        assert!(!stack.remove(id));
    }

    #[test]
    fn take_all_drains_and_reports_ids() {
        let mut stack = Stack::default();
        let first = stack.push("app", "一", "", 0);
        let second = stack.push("app", "二", "", 0);
        let ids = stack.take_all();
        assert_eq!(ids, vec![first, second]);
        assert!(stack.is_empty());
    }

    #[test]
    fn eviction_reports_the_oldest_id() {
        let mut stack = Stack::default();
        let mut first = 0;
        for index in 0..=MAX_VISIBLE {
            let id = stack.push("app", format!("第 {index} 条"), "", 0);
            if index == 0 {
                first = id;
            }
        }
        assert_eq!(stack.items().len(), MAX_VISIBLE);
        assert_eq!(stack.take_evicted(), vec![first]);
        assert!(stack.take_evicted().is_empty());
    }
}