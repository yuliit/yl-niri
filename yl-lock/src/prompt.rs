//! 密码输入状态机。
//!
//! 锁屏只需要「攒字符 → 提交 → 等结果」这一件事，所以这里刻意做得很小：
//! 不持有认证逻辑、不碰线程，认证结果由调用方回灌。
//!
//! 明文只在 [`Prompt::take`] 里交出去一次，之后缓冲区立刻清空——锁屏进程
//! 里不该有第二份密码副本，`Debug` 输出也刻意隐藏了内容。

use std::fmt;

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

/// 密码输入框的状态。
pub struct Prompt {
    buffer: String,
    status: Status,
    limit: usize,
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
        Self {
            buffer: String::new(),
            status: Status::Idle,
            limit: limit.max(1),
        }
    }

    /// 追加一个字符，返回是否真的吃下了（控制字符与超长输入会被拒绝）。
    ///
    /// 重新开始输入时会顺带清掉上一次的错误提示，符合「一动手就收起红字」
    /// 的交互习惯。
    pub fn push(&mut self, ch: char) -> bool {
        if self.status == Status::Checking || ch.is_control() || self.len() >= self.limit {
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

    /// 认证失败：记下原因，等待下一次输入。
    pub fn fail(&mut self, reason: impl Into<String>) {
        self.status = Status::Failed(reason.into());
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
}