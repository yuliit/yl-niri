//! 空闲策略的纯逻辑：从「已经空闲多少秒」推出该变暗、锁屏还是挂起。
//!
//! 这里只做判断，不做动作。变暗要调合成器亮度、锁屏要拉起 `yl-lock`、挂起
//! 要调 logind，这些都在 `yld`。分层的意义在于：阈值与阶段的先后关系最容易
//! 写错（比如把锁屏配得比变暗还早），而这类错误在真机上要等十分钟才暴露，
//! 必须能在单测里瞬间验证。
//!
//! 阈值语义：`0` 表示该阶段关闭。三个阶段按「挂起 > 锁屏 > 变暗」的严格程度
//! 取最高者，因此即使用户把锁屏时间配得比变暗还短，也不会出现「先锁屏、
//! 再变暗」这种倒序动作。

use crate::config::Idle;

/// 空闲到某个阶段该做的动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Action {
    /// 降低亮度，但画面仍可见。
    Dim,
    /// 锁屏。
    Lock,
    /// 挂起。
    Suspend,
}

impl Action {
    /// 严格程度，越大越严格。`Action` 的派生 `Ord` 已按声明顺序排列，这里
    /// 提供具名方法只是为了让调用方读起来更明确。
    pub fn rank(self) -> u8 {
        match self {
            Action::Dim => 0,
            Action::Lock => 1,
            Action::Suspend => 2,
        }
    }
}

/// 一份空闲配置折算出的策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    enabled: bool,
    dim_after: u32,
    lock_after: u32,
    suspend_after: u32,
}

impl Policy {
    pub fn new(
        enabled: bool,
        dim_after: u32,
        lock_after: u32,
        suspend_after: u32,
    ) -> Self {
        Self {
            enabled,
            dim_after,
            lock_after,
            suspend_after,
        }
    }

    pub fn from_idle(idle: &Idle) -> Self {
        Self::new(
            idle.enabled,
            idle.dim_after,
            idle.lock_after,
            idle.suspend_after,
        )
    }

    /// 全部阶段都关掉时没有任何动作，调用方可以据此完全跳过计时。
    pub fn is_active(&self) -> bool {
        self.enabled
            && (self.dim_after > 0
                || self.lock_after > 0
                || self.suspend_after > 0)
    }

    /// 当前空闲时长对应的最高阶段；`None` 表示还不该做任何事。
    pub fn action(&self, idle_secs: u32) -> Option<Action> {
        if !self.is_active() {
            return None;
        }
        if self.suspend_after > 0 && idle_secs >= self.suspend_after {
            return Some(Action::Suspend);
        }
        if self.lock_after > 0 && idle_secs >= self.lock_after {
            return Some(Action::Lock);
        }
        if self.dim_after > 0 && idle_secs >= self.dim_after {
            return Some(Action::Dim);
        }
        None
    }

    /// 下一个阶段的触发时刻（秒），用于把主循环的等待精确卡在阈值上。
    ///
    /// 返回严格大于 `idle_secs` 的最小启用阈值；已经越过全部阶段时返回
    /// `None`，此时调用方不需要再为「下一次变化」设超时。
    pub fn deadline(&self, idle_secs: u32) -> Option<u32> {
        if !self.is_active() {
            return None;
        }
        [self.dim_after, self.lock_after, self.suspend_after]
            .into_iter()
            .filter(|threshold| *threshold > 0 && *threshold > idle_secs)
            .min()
    }

    /// 所有启用阶段的阈值（秒），去重后从小到大排列。
    ///
    /// 供平台层按阈值逐个订阅合成器的空闲通知：让合成器自己计时比自己累计
    /// 更准，也免去每次事件循环的算术。全部阶段关闭时返回空。
    pub fn timeouts(&self) -> Vec<u32> {
        if !self.enabled {
            return Vec::new();
        }
        let mut out: Vec<u32> = Vec::new();
        for threshold in [self.dim_after, self.lock_after, self.suspend_after] {
            if threshold > 0 && !out.contains(&threshold) {
                out.push(threshold);
            }
        }
        out.sort_unstable();
        out
    }
}

/// 带状态的调度器：避免同一阶段被重复触发。
///
/// 主循环每 200 毫秒看一次时间，如果不记「已经锁过了」，就会每轮都去拉一次
/// 锁屏进程。`applied` 就是这个去重状态。
#[derive(Clone, Debug)]
pub struct Scheduler {
    policy: Policy,
    applied: Option<Action>,
}

impl Scheduler {
    pub fn new(policy: Policy) -> Self {
        Self {
            policy,
            applied: None,
        }
    }

    pub fn policy(&self) -> Policy {
        self.policy
    }

    /// 配置变化后替换策略。已经应用的阶段保留：改配置不应该让屏幕突然变亮，
    /// 是否撤销由 [`Scheduler::activity`] 或下一次 [`Scheduler::update`] 决定。
    pub fn configure(&mut self, policy: Policy) {
        self.policy = policy;
    }

    /// 当前已应用到的阶段。
    pub fn applied(&self) -> Option<Action> {
        self.applied
    }

    /// 按当前空闲时长推进状态，只在**升级**时返回新阶段。
    ///
    /// 降级不在这里返回：空闲时长只会因为用户操作归零，那条路径走
    /// [`Scheduler::activity`]，语义更清楚。
    pub fn update(&mut self, idle_secs: u32) -> Option<Action> {
        let target = self.policy.action(idle_secs)?;
        let stricter = match self.applied {
            Some(current) => target.rank() > current.rank(),
            None => true,
        };
        if stricter {
            self.applied = Some(target);
            return Some(target);
        }
        // 目标不比已应用的更严格（例如配置改动导致锁屏时间变长），
        // 把状态降到目标，但不产生动作。
        self.applied = Some(target);
        None
    }

    /// 用户有活动：清空已应用阶段，返回刚才处于的阶段，供调用方撤销。
    ///
    /// 返回值是「曾经到了哪一步」：变暗要恢复亮度，锁屏要解锁，挂起则无从
    /// 撤销（用户能操作就说明系统没挂起，状态本来就该清）。
    pub fn activity(&mut self) -> Option<Action> {
        self.applied.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(dim: u32, lock: u32, suspend: u32) -> Policy {
        Policy::new(true, dim, lock, suspend)
    }

    #[test]
    fn disabled_policy_never_acts() {
        let policy = Policy::new(false, 60, 120, 240);
        assert!(!policy.is_active());
        assert_eq!(policy.action(3600), None);
        assert_eq!(policy.deadline(0), None);
    }

    #[test]
    fn zero_thresholds_disable_each_stage() {
        let policy = Policy::new(true, 0, 0, 0);
        assert!(!policy.is_active());
        assert_eq!(policy.action(3600), None);
    }

    #[test]
    fn stages_follow_thresholds() {
        let policy = policy(60, 120, 240);
        assert_eq!(policy.action(59), None);
        assert_eq!(policy.action(60), Some(Action::Dim));
        assert_eq!(policy.action(119), Some(Action::Dim));
        assert_eq!(policy.action(120), Some(Action::Lock));
        assert_eq!(policy.action(240), Some(Action::Suspend));
    }

    #[test]
    fn out_of_order_thresholds_still_pick_the_strictest() {
        // 用户把锁屏配得比变暗还早：不能出现「先锁屏再变暗」。
        let policy = policy(600, 300, 900);
        assert_eq!(policy.action(300), Some(Action::Lock));
        assert_eq!(policy.action(600), Some(Action::Lock));
    }

    #[test]
    fn suspend_wins_over_lock_when_closer() {
        let policy = policy(300, 600, 400);
        assert_eq!(policy.action(400), Some(Action::Suspend));
    }

    #[test]
    fn deadline_points_at_the_next_enabled_threshold() {
        let policy = policy(60, 120, 240);
        assert_eq!(policy.deadline(0), Some(60));
        assert_eq!(policy.deadline(60), Some(120));
        assert_eq!(policy.deadline(239), Some(240));
        assert_eq!(policy.deadline(240), None);
    }

    #[test]
    fn deadline_skips_disabled_stages() {
        let policy = policy(0, 120, 0);
        assert_eq!(policy.deadline(0), Some(120));
        assert_eq!(policy.deadline(120), None);
    }

    #[test]
    fn timeouts_lists_only_enabled_stages() {
        assert_eq!(policy(60, 120, 240).timeouts(), vec![60, 120, 240]);
        assert_eq!(policy(0, 120, 0).timeouts(), vec![120]);
        assert_eq!(policy(0, 0, 0).timeouts(), Vec::<u32>::new());
        assert_eq!(
            Policy::new(false, 60, 120, 240).timeouts(),
            Vec::<u32>::new()
        );
    }

    #[test]
    fn timeouts_dedupes_equal_thresholds() {
        // 三个阶段配成同一个时间：只需要订阅一次，否则同一时刻会收到三条
        // 相同事件。
        assert_eq!(policy(300, 300, 300).timeouts(), vec![300]);
        // 乱序配置也要按时间先后排列，方便日志阅读。
        assert_eq!(policy(600, 300, 900).timeouts(), vec![300, 600, 900]);
    }

    #[test]
    fn scheduler_does_not_repeat_a_stage() {
        let mut scheduler = Scheduler::new(policy(60, 120, 240));
        assert_eq!(scheduler.update(30), None);
        assert_eq!(scheduler.update(61), Some(Action::Dim));
        assert_eq!(scheduler.update(80), None);
        assert_eq!(scheduler.update(130), Some(Action::Lock));
        assert_eq!(scheduler.update(300), Some(Action::Suspend));
        assert_eq!(scheduler.update(400), None);
    }

    #[test]
    fn activity_returns_and_clears_the_stage() {
        let mut scheduler = Scheduler::new(policy(60, 120, 240));
        scheduler.update(130);
        assert_eq!(scheduler.applied(), Some(Action::Lock));
        assert_eq!(scheduler.activity(), Some(Action::Lock));
        assert_eq!(scheduler.applied(), None);
        assert_eq!(scheduler.activity(), None);
        assert_eq!(scheduler.update(61), Some(Action::Dim));
    }

    #[test]
    fn relaxed_policy_downgrades_without_acting() {
        let mut scheduler = Scheduler::new(policy(60, 120, 240));
        assert_eq!(scheduler.update(250), Some(Action::Suspend));
        scheduler.configure(policy(60, 120, 0));
        // 挂起阶段被关掉，状态降到锁屏，但不该重新触发锁屏动作。
        assert_eq!(scheduler.update(250), None);
        assert_eq!(scheduler.applied(), Some(Action::Lock));
    }

    #[test]
    fn from_idle_reads_config_fields() {
        let idle = Idle {
            enabled: true,
            dim_after: 300,
            lock_after: 600,
            suspend_after: 0,
        };
        let policy = Policy::from_idle(&idle);
        assert_eq!(policy.action(600), Some(Action::Lock));
        assert_eq!(policy.deadline(300), Some(600));
    }
}
