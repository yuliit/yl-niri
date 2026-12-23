//! 主循环的等待节拍。
//!
//! 每个窗口外壳的主循环（`yl-app` 的普通窗口、layer-shell 组件的
//! `main_loop`）都要回答同一个问题：这次 `poll` 该等多久。答错了会有两种
//! 后果——等太长，动画一格一格地跳；等太短，静止时白转一圈把 CPU 烧掉。
//! 十来处循环曾各写一份 `match (dirty, animating, committed)`，分支顺序与
//! 兜底值稍有出入就会出现「这个组件顺滑、那个组件卡顿」。判定收敛到这里，
//! 常量也只有一份。

use crate::Frame;

/// 动画期间的单帧等待上限：约 60fps，收敛后立刻回到阻塞。
pub const ANIM_WAIT_MS: u32 = 16;

/// 静止时的兜底等待。正常唤醒靠 Wayland fd 与 IPC 监听，这个值只是
/// 「万一没人叫醒」时的安全网。
pub const IDLE_WAIT_MS: u32 = 500;

/// 本次 `poll` 的等待时长。
///
/// 有内容要重画就立刻返回 0；反馈动画进行中跟着合成器节拍走——上一帧真的
/// 提交上屏（`committed`）就等它回报帧事件再画下一帧，没提交出内容时退回
/// 定时器节拍，免得等一个永远不会到来的帧事件；两者都不是就睡到 `idle`。
///
/// `frame_wait` 只在需要等帧事件时调用，调用方把自己的 `frame_wait` 传进来
/// 即可，不用为「表面还不存在」之类的分支再写一遍。
pub fn wait_ms(
    dirty: bool,
    animating: bool,
    committed: bool,
    idle: u32,
    frame_wait: impl FnOnce() -> u32,
) -> u32 {
    if dirty {
        return 0;
    }
    if !animating {
        return idle;
    }
    if committed {
        frame_wait()
    } else {
        ANIM_WAIT_MS
    }
}

/// 以 `base` 为上限的动画节拍。
///
/// 用于「本来就有别的唤醒理由」的循环（时钟跳变、下一帧画面时刻）：不在动画
/// 里就照常睡到 `base`，动画中把等待压到一帧，上一帧提交过就等它回报上屏。
pub fn cap_ms(
    base: u32,
    animating: bool,
    committed: bool,
    frame_wait: impl FnOnce() -> u32,
) -> u32 {
    if !animating {
        return base;
    }
    base.min(if committed {
        frame_wait()
    } else {
        ANIM_WAIT_MS
    })
}

/// 等到画面该翻下一页的时刻，最多 `idle`。
///
/// 播放器按自己的帧时刻醒来（视频 30/60fps、音乐按播放位置），没有下一帧时
/// 睡到兜底时长。
pub fn next_frame_wait(frame: Option<&Frame>, idle: u32) -> u32 {
    frame
        .and_then(Frame::next_frame_in)
        .map(|duration| (duration.as_millis() as u32).min(idle))
        .unwrap_or(idle)
}

#[cfg(test)]
mod tests {
    use super::{cap_ms, wait_ms, ANIM_WAIT_MS};

    #[test]
    fn dirty_frame_draws_immediately() {
        let mut asked = false;
        let wait = wait_ms(true, true, true, 500, || {
            asked = true;
            7
        });
        assert_eq!(wait, 0);
        assert!(!asked, "要重画时不该再去等帧事件");
    }

    #[test]
    fn animation_waits_for_frame_event_only_after_commit() {
        assert_eq!(wait_ms(false, true, true, 500, || 7), 7);
        assert_eq!(wait_ms(false, true, false, 500, || 7), ANIM_WAIT_MS);
    }

    #[test]
    fn idle_falls_back_to_timer() {
        assert_eq!(wait_ms(false, false, true, 500, || 7), 500);
        assert_eq!(wait_ms(false, false, false, 900, || 7), 900);
    }

    #[test]
    fn cap_keeps_base_outside_animation() {
        assert_eq!(cap_ms(250, false, true, || 7), 250);
        assert_eq!(cap_ms(250, true, true, || 7), 7);
        assert_eq!(cap_ms(250, true, false, || 7), ANIM_WAIT_MS);
        // 帧事件报回来的时间更长时，仍以 `base` 封顶。
        assert_eq!(cap_ms(10, true, true, || 40), 10);
    }
}
