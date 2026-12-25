//! 空闲策略的纯逻辑：从「已经空闲多少秒」推出该变暗、锁屏还是挂起。
//! 这里只做判断，不做动作。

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
    /// 降级不在这里返回：空闲时长只会因用户操作归零，那条路径走 [`Self::reset`]。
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
