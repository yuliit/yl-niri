//! 密码输入状态机。
//!
//! 锁屏只需要「攒字符 → 提交 → 等结果」这一件事，所以这里刻意做得很小：
//! 不持有认证逻辑、不碰线程，认证结果由调用方回灌。
//!
//! 明文只在 [`Prompt::take`] 里交出去一次，之后缓冲区立刻清空——锁屏进程
//! 里不该有第二份密码副本，`Debug` 输出也刻意隐藏了内容。

use std::fmt;

use yl_ui::style::Durations;

/// 认证状态。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Status {
    /// 等待输入。
    #[default]
    Idle,
    /// 已提交，正在等认证结果。
    Checking,
    /// 认证失败，带上原因。
    Failed(String),
}

/// 密码框抖动：认证失败时横向晃几下再收住。
///
/// 抖动只是「看得见的反馈」，真正的提示仍是失败原因本身；因此这里只保存
/// 一个已播放时长，偏移量由正弦 + 衰减算出来，随时可以重算，不需要记帧。
/// 时长取自 M3 时长令牌的 `medium4`，随 `motion.durations` 三档一起缩放，
/// 不再单独写死一个 420ms。
pub const SHAKE_MS: u32 = Durations::standard().medium4;
const SHAKE_AMPLITUDE: f32 = 9.0;
const SHAKE_FREQUENCY: f32 = 0.045;

/// 密码输入框的状态。
pub struct Prompt {
    buffer: String,
    status: Status,
    limit: usize,
    shake_elapsed: Option<f32>,
    /// 抖动总时长（毫秒），由配置驱动的时长令牌给出。
    shake_ms: f32,
}

impl Default for Prompt {
    fn default() -> Self {
        Self::new(Self::DEFAULT_LIMIT)
    }
}

impl fmt::Debug for Prompt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Prompt")
            .field("length", &self.len())
            .field("status", &self.status)
            .finish()
    }
}

impl Prompt {
    /// 默认最多接受 256 个字符，足够长又不会让缓冲区失控。
    pub const DEFAULT_LIMIT: usize = 256;

    pub fn new(limit: usize) -> Self {
        Self::with_duration(limit, SHAKE_MS)
    }

    /// 指定抖动时长（毫秒）构造。
    ///
    /// 时长非法（0 或非有限值）时退回默认令牌值：抖动为零长度等于没有反馈，
    /// 配置写错不该让错误提示彻底静默。
    pub fn with_duration(limit: usize, shake_ms: u32) -> Self {
        let shake_ms = if shake_ms == 0 { SHAKE_MS } else { shake_ms };
        Self {
            buffer: String::new(),
            status: Status::Idle,
            limit: limit.max(1),
            shake_elapsed: None,
            shake_ms: shake_ms as f32,
        }
    }

    /// 追加一个字符，返回是否真的吃下了（控制字符与超长输入会被拒绝）。
    ///
    /// 重新开始输入时会顺带清掉上一次的错误提示，符合「一动手就收起红字」
    /// 的交互习惯。
    pub fn push(&mut self, ch: char) -> bool {
        if self.status == Status::Checking
            || ch.is_control()
            || self.len() >= self.limit
        {
            return false;
        }
        self.buffer.push(ch);
        if matches!(self.status, Status::Failed(_)) {
            self.status = Status::Idle;
        }
        true
    }

    /// 删掉最后一个字符。
    pub fn backspace(&mut self) -> bool {
        if self.status == Status::Checking {
            return false;
        }
        let changed = self.buffer.pop().is_some();
        if changed && matches!(self.status, Status::Failed(_)) {
            self.status = Status::Idle;
        }
        changed
    }

    /// 已输入的字符数。
    pub fn len(&self) -> usize {
        self.buffer.chars().count()
    }

    pub fn is_empty(&self) -> bool {
        self.buffer.is_empty()
    }

    /// 提交：交出明文并把状态切到「验证中」。
    ///
    /// 空输入与重复提交都返回 `None`，调用方据此判断是否需要重绘。
    pub fn take(&mut self) -> Option<String> {
        if self.buffer.is_empty() || self.status == Status::Checking {
            return None;
        }
        self.status = Status::Checking;
        Some(std::mem::take(&mut self.buffer))
    }

    /// 回到时钟锁屏时把输入框恢复原样：清空已输入内容、收起提示、停掉抖动。
    ///
    /// 认证还在路上也没关系——`poll_auth` 只在登录阶段回灌结果，晚到的
    /// 失败提示不会挂到一个已经收起来的密码框上。
    pub fn reset(&mut self) {
        self.buffer.clear();
        self.status = Status::Idle;
        self.shake_elapsed = None;
    }

    /// 认证失败：记下原因并让密码框抖一下。
    ///
    /// 提交时缓冲区已经清空，因此这里不需要再擦一次输入——用户看到的
    /// 就是「密码消失 + 卡片抖 + 红字提示」。
    pub fn fail(&mut self, reason: impl Into<String>) {
        self.status = Status::Failed(reason.into());
        self.shake_elapsed = Some(0.0);
    }

    /// 推进抖动动画，返回是否还要继续重绘。
    pub fn advance(&mut self, dt_ms: f32) -> bool {
        let Some(elapsed) = self.shake_elapsed.as_mut() else {
            return false;
        };
        if dt_ms.is_finite() && dt_ms > 0.0 {
            *elapsed += dt_ms;
        }
        if *elapsed >= self.shake_ms {
            self.shake_elapsed = None;
            return false;
        }
        true
    }

    /// 当前的横向偏移，单位像素。
    pub fn shake_offset(&self) -> f32 {
        let Some(elapsed) = self.shake_elapsed else {
            return 0.0;
        };
        let decay = 1.0 - (elapsed / self.shake_ms).clamp(0.0, 1.0);
        (elapsed * SHAKE_FREQUENCY).sin() * SHAKE_AMPLITUDE * decay * decay
    }

    pub fn is_shaking(&self) -> bool {
        self.shake_elapsed.is_some()
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    pub fn is_checking(&self) -> bool {
        self.status == Status::Checking
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_accumulates_characters() {
        let mut prompt = Prompt::default();
        assert!(prompt.push('a'));
        assert!(prompt.push('b'));
        assert_eq!(prompt.len(), 2);
        assert_eq!(prompt.status(), &Status::Idle);
    }

    #[test]
    fn control_characters_are_rejected() {
        let mut prompt = Prompt::default();
        assert!(!prompt.push('\n'));
        assert!(!prompt.push('\t'));
        assert!(prompt.is_empty());
    }

    #[test]
    fn limit_stops_overflow() {
        let mut prompt = Prompt::new(3);
        for ch in ['a', 'b', 'c'] {
            assert!(prompt.push(ch));
        }
        assert!(!prompt.push('d'), "超长输入必须被拒绝");
        assert_eq!(prompt.len(), 3);
    }

    #[test]
    fn backspace_removes_last_character() {
        let mut prompt = Prompt::default();
        prompt.push('x');
        prompt.push('y');
        assert!(prompt.backspace());
        assert_eq!(prompt.len(), 1);
        assert!(prompt.backspace());
        assert!(!prompt.backspace(), "空缓冲再删不该报变化");
    }

    #[test]
    fn take_hands_out_plaintext_once() {
        let mut prompt = Prompt::default();
        prompt.push('s');
        prompt.push('e');
        prompt.push('c');
        assert_eq!(prompt.take().as_deref(), Some("sec"));
        assert!(prompt.is_empty(), "交出后缓冲区必须清空");
        assert!(prompt.is_checking());
        assert_eq!(prompt.take(), None, "验证中不能重复提交");
    }

    #[test]
    fn empty_take_is_rejected() {
        let mut prompt = Prompt::default();
        assert_eq!(prompt.take(), None);
        assert_eq!(prompt.status(), &Status::Idle);
    }

    #[test]
    fn typing_clears_previous_error() {
        let mut prompt = Prompt::default();
        prompt.fail("密码错误");
        assert!(matches!(prompt.status(), Status::Failed(_)));
        prompt.push('a');
        assert_eq!(prompt.status(), &Status::Idle);
    }

    #[test]
    fn checking_blocks_editing() {
        let mut prompt = Prompt::default();
        prompt.push('a');
        prompt.take();
        assert!(!prompt.push('b'));
        assert!(!prompt.backspace());
    }

    #[test]
    fn debug_does_not_leak_password() {
        let mut prompt = Prompt::default();
        prompt.push('z');
        let text = format!("{prompt:?}");
        assert!(text.contains("length: 1"));
        assert!(!text.contains('z'), "Debug 输出不能包含密码内容");
    }

    #[test]
    fn failure_starts_and_settles_a_shake() {
        let mut prompt = Prompt::default();
        assert!(!prompt.is_shaking());
        assert_eq!(prompt.shake_offset(), 0.0);
        prompt.fail("密码错误");
        assert!(prompt.is_shaking(), "失败必须触发抖动");
        assert_eq!(prompt.shake_offset(), 0.0, "抖动从零位移开始");
        assert!(prompt.advance(100.0));
        assert!(prompt.shake_offset().abs() > 0.0, "中途应有位移");
        assert!(prompt.advance(200.0), "累计 300ms 仍在抖");
        assert!(!prompt.advance(200.0), "累计超过时长后收敛");
        assert!(!prompt.is_shaking());
        assert_eq!(prompt.shake_offset(), 0.0, "抖动结束后必须回正");
    }

    #[test]
    fn shake_offset_stays_bounded() {
        let mut prompt = Prompt::default();
        prompt.fail("密码错误");
        let mut peak = 0.0_f32;
        for _ in 0..42 {
            prompt.advance(10.0);
            peak = peak.max(prompt.shake_offset().abs());
        }
        assert!(peak <= 9.0, "位移不该超过振幅，实际 {peak}");
        assert!(peak > 2.0, "抖动幅度太小会看不见，实际 {peak}");
    }

    #[test]
    fn custom_duration_controls_shake_length() {
        let mut prompt = Prompt::with_duration(Prompt::DEFAULT_LIMIT, 100);
        prompt.fail("密码错误");
        assert!(prompt.is_shaking());
        assert!(prompt.advance(50.0), "半程仍在抖");
        assert!(!prompt.advance(60.0), "超过自定义时长后收敛");
        assert!(!prompt.is_shaking());
        assert_eq!(prompt.shake_offset(), 0.0);
    }

    #[test]
    fn zero_duration_falls_back_to_token() {
        let mut prompt = Prompt::with_duration(Prompt::DEFAULT_LIMIT, 0);
        prompt.fail("密码错误");
        assert!(prompt.advance(100.0), "退回令牌时长后不会立刻收敛");
        assert!(prompt.is_shaking());
    }
}
