//! 文本光标的闪烁节拍。
//!
//! 光标不靠定时器翻转，而是由「距锚点多久」直接算出相位：等待间隔被截断
//! 时，累加式相位会越走越慢，最后停在同侧不再闪。各组件把同一个锚点交给
//! [`caret_lit`]，闪烁节奏就天然一致。

/// 光标的半周期：亮一秒、灭一秒。
///
/// 登录层、面板、设置与文件管理器的输入框共用这一个值，全桌面的光标节奏
/// 才不会各闪各的。
pub const CARET_BLINK_MS: u128 = 1_000;

/// 距锚点 `elapsed_ms` 时光标是否该亮。
pub fn caret_lit(elapsed_ms: u128) -> bool {
    (elapsed_ms / CARET_BLINK_MS) % 2 == 0
}

/// 距光标下一次翻转还有多少毫秒，用作下一次唤醒的等待上限。
///
/// 不把这一帧直接排成固定频率：只在翻转点上醒一次，其余时间照旧阻塞，
/// 一个输入框不该让整窗以 60fps 空转。
pub fn caret_remaining(elapsed_ms: u128) -> u32 {
    let phase = (elapsed_ms % CARET_BLINK_MS) as u32;
    (CARET_BLINK_MS as u32 - phase).max(1)
}
