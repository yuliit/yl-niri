//! 状态栏的可变数据，绘制时只读。

use crate::power::Battery;

/// 一帧绘制所需的状态。
#[derive(Clone, Debug, Default)]
pub struct BarState {
    /// 左岛标题；为空时退回品牌占位。
    pub title: String,
    /// 中岛时钟文本。
    pub clock: String,
    /// 右岛电池，读不到时为 `None`。
    pub battery: Option<Battery>,
}
