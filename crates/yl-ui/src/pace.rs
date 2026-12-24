//! 主循环的等待节拍。
//!
//! 每个窗口外壳的主循环（`yl-app` 的普通窗口、layer-shell 组件的表面）都要算出
//! 下一次唤醒的时间，规则收在这里统一。

use crate::Frame;

/// 动画期间的单帧等待上限：约 60fps，收敛后立刻回到阻塞。
pub const ANIM_WAIT_MS: u32 = 16;

/// 静止时的兜底等待。正常唤醒靠 Wayland fd 与 IPC 监听，这个值只是
/// 「万一没人叫醒」时的安全网。
pub const IDLE_WAIT_MS: u32 = 500;

/// 本次 `poll` 的等待时长。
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
