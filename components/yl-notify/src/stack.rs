//! 通知栈：只保存可见条目与到期时间，不碰任何 IO。
//!
//! 到期判定用 `std::time::Instant`，因此在任何平台都能单测；真正的计时精度
//! 由主循环的轮询间隔决定，通知场景不需要毫秒级精度。

use std::time::{Duration, Instant};

use yl_ui::{Durations, Easing};

/// 最多同时显示几条，超出的先挤掉最旧的一条。
pub const MAX_VISIBLE: usize = 4;

/// 退场动画时长（毫秒），取自统一时长令牌。
///
/// 条目被关闭后不会立刻消失，而是先播一段淡出滑出，动画结束才真正移除；
/// 这样点击关闭时不会出现「卡片瞬间蒸发」的突兀感。退场比入场短一档：
/// 用户已经决定关掉它，动画只需交代「它走了」。
pub const LEAVE_MS: u64 = Durations::standard().short3 as u64;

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
    /// 退场动画开始时刻；`Some` 表示正在淡出，动画播完才会被移除。
    pub leaving: Option<Instant>,
}

impl Notification {
    /// 到期时刻。
    pub fn expires_at(&self) -> Option<Instant> {
        self.ttl.map(|ttl| self.created + ttl)
    }

    /// 是否已到期。已经开始退场的条目不再重复触发到期。
    pub fn is_expired(&self, now: Instant) -> bool {
        self.leaving.is_none() && self.expires_at().is_some_and(|at| now >= at)
    }

    /// 退场进度 0..1；未在退场时为 0。
    ///
    /// 走 M3 强调加速曲线：起步时还看得见，随后加速离开，比线性淡出更像
    /// 「被用户推走」而不是「原地蒸发」。
    pub fn leave_progress(&self, now: Instant) -> f32 {
        let Some(start) = self.leaving else {
            return 0.0;
        };
        let elapsed = now.saturating_duration_since(start).as_millis() as f32;
        Easing::EmphasizedAccelerate.apply(elapsed / LEAVE_MS as f32)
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
            leaving: None,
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
            if let Some(item) =
                self.items.iter_mut().find(|item| item.id == replaces)
            {
                item.app = app.into();
                item.title = title.into();
                item.body = body.into();
                item.created = Instant::now();
                item.ttl = ttl_of(ttl_ms);
                // 正在退场的同一条被更新时重新点亮，避免「刚淡出又突然消失」。
                item.leaving = None;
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
            leaving: None,
        });
        id
    }

    fn insert(&mut self, item: Notification) {
        // 正在退场的条目不再占可见名额，否则连发几条新通知会把淡出动画挤掉。
        while self
            .items
            .iter()
            .filter(|item| item.leaving.is_none())
            .count()
            >= MAX_VISIBLE
        {
            match self.items.iter().position(|item| item.leaving.is_none()) {
                Some(index) => self.evicted.push(self.items.remove(index).id),
                None => break,
            }
        }
        self.items.push(item);
    }

    /// 取走因超出上限而被挤掉的 id。
    pub fn take_evicted(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.evicted)
    }

    /// 移除指定 id，返回是否有变化。仅供测试直接清理，运行时走退场动画。
    #[cfg(test)]
    pub fn remove(&mut self, id: u32) -> bool {
        self.evicted.retain(|pending| *pending != id);
        let before = self.items.len();
        self.items.retain(|item| item.id != id);
        self.items.len() != before
    }

    /// 请求关闭指定 id：开始退场动画而不是立刻移除。
    ///
    /// 已经在退场的条目不会重新计时，避免重复触发把动画卡在半路。
    pub fn dismiss(&mut self, id: u32, now: Instant) -> bool {
        match self.items.iter_mut().find(|item| item.id == id) {
            Some(item) if item.leaving.is_none() => {
                item.leaving = Some(now);
                true
            }
            _ => false,
        }
    }

    /// 清掉退场动画已经播完的条目，返回是否有变化。
    pub fn sweep(&mut self, now: Instant) -> bool {
        let before = self.items.len();
        self.items.retain(|item| item.leave_progress(now) < 1.0);
        self.items.len() != before
    }

    /// 移除已到期的条目，返回是否有变化。
    #[cfg(test)]
    pub fn expire(&mut self, now: Instant) -> bool {
        !self.expire_ids(now).is_empty()
    }

    /// 让已到期的条目进入退场动画，返回它们的 id，供广播 `NotificationClosed`。
    pub fn expire_ids(&mut self, now: Instant) -> Vec<u32> {
        let mut expired = Vec::new();
        for item in &mut self.items {
            if item.is_expired(now) {
                item.leaving = Some(now);
                expired.push(item.id);
            }
        }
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
            .filter(|item| item.leaving.is_none())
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
    fn expired_items_leave_then_get_swept() {
        let mut stack = Stack::default();
        stack.push("app", "标题", "", 1_000);
        let later = Instant::now() + Duration::from_millis(2_000);
        assert!(stack.expire(later));
        // 到期只是开始退场，卡片还要留在屏幕上把动画播完。
        assert_eq!(stack.items().len(), 1);
        assert!(stack.items()[0].leave_progress(later) < 1.0);
        let done = later + Duration::from_millis(LEAVE_MS);
        assert!(stack.sweep(done));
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
    fn expire_ids_marks_items_leaving() {
        let mut stack = Stack::default();
        stack.push("app", "短期", "", 1_000);
        stack.push("app", "永久", "", 0);
        let later = Instant::now() + Duration::from_millis(2_000);
        let expired = stack.expire_ids(later);
        assert_eq!(expired.len(), 1);
        // 到期只是开始退场，播完动画后才真正移除。
        assert_eq!(stack.items().len(), 2);
        assert!(stack.items()[0].leave_progress(later) < 1.0);
        assert!(stack.sweep(later + Duration::from_millis(LEAVE_MS)));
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
    fn dismiss_keeps_card_until_animation_ends() {
        let mut stack = Stack::default();
        let id = stack.push("app", "标题", "", 0);
        let now = Instant::now();
        assert!(stack.dismiss(id, now));
        // 退场期间卡片仍在，命中测试也靠 leave 进度把它排除掉。
        assert_eq!(stack.items().len(), 1);
        assert!(stack.items()[0].leave_progress(now) < 1.0);
        // 重复请求不会重新计时。
        assert!(!stack.dismiss(id, now + Duration::from_millis(80)));
        assert!(stack.sweep(now + Duration::from_millis(LEAVE_MS)));
        assert!(stack.is_empty());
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
