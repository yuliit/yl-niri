//! 普通窗口的尺寸与边缘缩放。
//!
//! 三件事都放在这里，各组件只调用不重复实现：
//!
//! - **初始尺寸**：配置里的 [`SizeTier`] 缩放组件基准尺寸；
//! - **记住尺寸**：用户拖过的尺寸落到 `~/.local/state/yl-niri-shell/windows/`，
//!   下次打开优先使用。状态与配置分离，删掉状态文件即恢复档位尺寸；
//! - **边缘命中**：无边框窗口没有服务端装饰，边缘缩放只能自己做，
//!   把「点到的是哪条边」抽成纯函数，八个方向的组合由两条轴推出。

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::config::{Config, SizeTier};
use crate::paths;

/// 边缘缩放的命中宽度。
///
/// 取 4dp：再宽就会压到页头关闭按钮的命中区（`chrome::CLOSE_HIT` 已经贴到
/// 窗口右边），再窄鼠标不好抓。四角沿用同一宽度，命中区自然拼成 L 形。
pub const RESIZE_BORDER: f32 = 4.0;

/// 记住的窗口尺寸，序列化为一份小 TOML。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RememberedSize {
    pub width: u32,
    pub height: u32,
}

/// 窗口边缘的缩放方向，可同时命中两条轴（角落）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ResizeEdges {
    pub top: bool,
    pub bottom: bool,
    pub left: bool,
    pub right: bool,
}

impl ResizeEdges {
    /// 是否一个方向都没命中。
    pub fn is_empty(self) -> bool {
        !(self.top || self.bottom || self.left || self.right)
    }
}

/// 边缘命中：返回指针落在窗口哪几条边上，不在边缘时返回 `None`。
///
/// `width` / `height` 是窗口当前尺寸，坐标原点在窗口左上角。
pub fn resize_edges(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    border: f32,
) -> Option<ResizeEdges> {
    if border <= 0.0 || x < 0.0 || y < 0.0 || x > width || y > height {
        return None;
    }
    let edges = ResizeEdges {
        top: y <= border,
        bottom: y >= height - border,
        left: x <= border,
        right: x >= width - border,
    };
    (!edges.is_empty()).then_some(edges)
}

/// 读取某个窗口上次的尺寸；文件缺失或损坏都按「没有记录」处理。
pub fn remembered(app_id: &str) -> Option<(u32, u32)> {
    load(&paths::window_state_file(app_id))
}

/// 记下某个窗口的尺寸。失败静默：记不住尺寸不该影响窗口本身。
pub fn remember(app_id: &str, width: u32, height: u32) {
    let _ = save(&paths::window_state_file(app_id), width, height);
}

/// 计算窗口的初始尺寸：记住的尺寸优先，否则按档位缩放基准尺寸。
pub fn initial_size(
    app_id: &str,
    base: (u32, u32),
    tier: SizeTier,
    remember_size: bool,
) -> (u32, u32) {
    if remember_size {
        if let Some(size) = remembered(app_id) {
            return size;
        }
    }
    scaled(base, tier)
}

/// 按档位缩放基准尺寸，结果取整到偶数：缩放后奇数宽高在 2x 屏上会糊。
fn scaled((width, height): (u32, u32), tier: SizeTier) -> (u32, u32) {
    let scale = tier.scale();
    let round = |value: u32| {
        let scaled = (value as f32 * scale).round() as u32;
        scaled.max(2) & !1
    };
    (round(width), round(height))
}

fn load(path: &Path) -> Option<(u32, u32)> {
    let text = paths::read_to_string(path)?;
    let size: RememberedSize = toml::from_str(&text).ok()?;
    (size.width > 0 && size.height > 0).then_some((size.width, size.height))
}

fn save(path: &Path, width: u32, height: u32) -> std::io::Result<()> {
    let size = RememberedSize { width, height };
    let text = toml::to_string(&size)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    paths::atomic_write(path, &text)
}

/// 窗口尺寸会话：算初始尺寸、收集合成器配置的尺寸、空闲时落盘。
///
/// 拖动缩放期间合成器会连发多条 `Configured`，逐条写文件纯属浪费 IO，
/// 因此这里只把最新尺寸挂起，由组件在「没有事件也没有重绘」的空闲轮次
/// 调用 [`WindowSizing::flush`] 落一次盘。会话销毁时再兜底落一次，
/// 用户点关闭退出也不会丢掉最后一次调整。
pub struct WindowSizing {
    app_id: &'static str,
    remember: bool,
    initial: (u32, u32),
    pending: Option<(u32, u32)>,
    /// 用户是否亲手拖过边缘。
    ///
    /// 只有亲手拖过才记尺寸：启动时合成器也会下发一条 configure（平铺布局
    /// 甚至会给一个和请求不同的尺寸），把它当用户选择记下来会让每个窗口
    /// 第一次打开就写盘，而且记下的其实是布局结果而不是用户意图。
    armed: bool,
}

impl WindowSizing {
    /// 按配置算出某个窗口的初始尺寸。
    pub fn new(
        app_id: &'static str,
        config: &Config,
        base: (u32, u32),
    ) -> Self {
        let window = &config.window;
        Self {
            app_id,
            remember: window.remember,
            initial: initial_size(app_id, base, window.size, window.remember),
            pending: None,
            armed: false,
        }
    }

    /// 创建窗口时使用的尺寸。
    pub fn initial(&self) -> (u32, u32) {
        self.initial
    }

    /// 用户开始拖边缘缩放：从这一刻起，合成器回报的尺寸值得记住。
    pub fn begin_resize(&mut self) {
        self.armed = true;
    }

    /// 合成器配置了新尺寸：只挂起，不立刻落盘。
    pub fn on_configured(&mut self, width: u32, height: u32) {
        if self.remember && self.armed && width > 0 && height > 0 {
            self.pending = Some((width, height));
        }
    }

    /// 把挂起的尺寸落盘；没有待写内容时什么也不做。
    pub fn flush(&mut self) {
        if let Some((width, height)) = self.pending.take() {
            remember(self.app_id, width, height);
        }
    }
}

impl Drop for WindowSizing {
    fn drop(&mut self) {
        self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiers_scale_the_base_size() {
        let base = (1000, 640);
        assert_eq!(scaled(base, SizeTier::Standard), base);
        let compact = scaled(base, SizeTier::Compact);
        assert_eq!(compact, (850, 544));
        let relaxed = scaled(base, SizeTier::Relaxed);
        assert_eq!(relaxed, (1150, 736));
        // 缩放结果一律是偶数，2x 屏上不会出现半像素
        assert_eq!(compact.0 % 2, 0);
        assert_eq!(compact.1 % 2, 0);
    }

    #[test]
    fn edges_hit_only_the_outer_ring() {
        let border = RESIZE_BORDER;
        let (w, h) = (100.0, 60.0);
        assert_eq!(
            resize_edges(0.0, 30.0, w, h, border),
            Some(ResizeEdges {
                top: false,
                bottom: false,
                left: true,
                right: false,
            })
        );
        assert_eq!(
            resize_edges(2.0, 1.0, w, h, border),
            Some(ResizeEdges {
                top: true,
                bottom: false,
                left: true,
                right: false,
            })
        );
        assert_eq!(
            resize_edges(99.0, 59.0, w, h, border),
            Some(ResizeEdges {
                top: false,
                bottom: true,
                left: false,
                right: true,
            })
        );
        assert_eq!(resize_edges(50.0, 30.0, w, h, border), None);
        // 窗口外的坐标不算边缘，避免浮层误吃窗口外的按下
        assert_eq!(resize_edges(-1.0, 30.0, w, h, border), None);
    }

    #[test]
    fn size_roundtrip_through_state_file() {
        let dir = std::env::temp_dir().join("yl-core-window-test");
        let path = dir.join("yl-files.toml");
        save(&path, 1024, 720).unwrap();
        assert_eq!(load(&path), Some((1024, 720)));
        // 损坏的文件按「没有记录」处理，不能让窗口打不开
        std::fs::write(&path, "width = \"oops\"").unwrap();
        assert_eq!(load(&path), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn initial_size_prefers_the_remembered_one() {
        // 不读状态文件时按档位缩放
        assert_eq!(
            initial_size(
                "yl-core-never-used",
                (1000, 640),
                SizeTier::Compact,
                false
            ),
            (850, 544)
        );
    }

    #[test]
    fn sizing_flushes_only_when_remembering() {
        let config = Config {
            window: crate::config::Window {
                size: SizeTier::Standard,
                remember: false,
            },
            ..Config::default()
        };
        let mut sizing = WindowSizing::new("yl-core-noop", &config, (800, 600));
        assert_eq!(sizing.initial(), (800, 600));
        sizing.on_configured(900, 700);
        sizing.flush();
        assert_eq!(sizing.pending, None);
    }

    #[test]
    fn startup_configure_is_not_remembered() {
        // 启动时合成器下发的那条 configure 不是用户意图，不该被记下。
        let config = Config::default();
        let mut sizing =
            WindowSizing::new("yl-core-never-used-2", &config, (800, 600));
        sizing.on_configured(1234, 987);
        assert_eq!(sizing.pending, None);
        // 拖过边缘之后才记。
        sizing.begin_resize();
        sizing.on_configured(1234, 987);
        assert_eq!(sizing.pending, Some((1234, 987)));
        sizing.pending = None;
    }
}
