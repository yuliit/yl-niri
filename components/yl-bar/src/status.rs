//! 右岛状态图标的采样：输入法、音量、网络、蓝牙。
//!
//! 网络与蓝牙直接读 sysfs / procfs；音量问 `wpctl`（读写逻辑在
//! `yl_core::audio`，与快捷设置的音量行共用一份实现）；输入法读 yl-ime
//! 写下的状态文件（见 [`crate::ime`]），不启任何外部进程。读不到时按
//! 「不可用」画，而不是让状态栏整块消失；采样结果带 `PartialEq`，没变化
//! 就不重绘。
//!
//! 音量与麦克风合并成一个扬声器图标（与 Win11 一致）：状态栏上只留一个
//! 「当前放多大」的读数，麦克风音量在点开音量面板后单独调，两个图标并排
//! 只会让右岛变宽而信息量不变。

use std::path::Path;

use yl_core::audio;
use yl_core::generated::BarModules;
use yl_core::net::parse_wireless;

/// 图标种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayKind {
    /// 无线网络：扇形随信号档位变化。
    Network,
    /// 有线网络：显示器 + 插头，有线机器上不该出现 wifi 扇形。
    NetworkWired,
    Bluetooth,
    /// 输出音量：滚轮加减、点击打开音量面板。
    Audio,
    Ime,
    /// 面板入口：点击唤起快捷设置。
    Tray,
    /// 应用托盘入口：一个折叠箭头，点开才是第三方应用的图标。
    ///
    /// 不由 [`read`] 产出：只有系统托盘里真的收到了第三方图标才值得占一格，
    /// 所以由主循环按快照决定是否追加。
    TrayMore,
}

/// 一个托盘图标及其状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrayItem {
    pub kind: TrayKind,
    /// 是否处于可用状态；不可用时用次级色画，仍然可点。
    pub active: bool,
    /// 数值：网络是信号档位 0..=4，音量是百分比 0..=100。
    pub level: u8,
    /// 是否静音，音量图标用得上。
    pub muted: bool,
}

/// 按模块开关采样一帧内置图标。
///
/// 顺序即右岛的排列顺序：输入法、音量、网络、蓝牙、快捷设置入口。应用托盘的
/// 折叠箭头由主循环插在最前面（见 `main`），第三方应用图标不进状态栏。
pub fn read(modules: &BarModules) -> Vec<TrayItem> {
    let mut items = Vec::with_capacity(6);
    if modules.ime {
        if let Some(item) = ime() {
            items.push(item);
        }
    }
    if modules.audio || modules.mic {
        items.push(volume());
    }
    if modules.network {
        items.push(network());
    }
    if modules.bluetooth {
        if let Some(item) = bluetooth() {
            items.push(item);
        }
    }
    if modules.tray {
        items.push(TrayItem {
            kind: TrayKind::Tray,
            active: true,
            level: 0,
            muted: false,
        });
    }
    items
}

/// 音量图标：读默认输出设备的百分比与静音状态。
fn volume() -> TrayItem {
    let device = audio::read(audio::SINK);
    TrayItem {
        kind: TrayKind::Audio,
        active: device.available,
        level: device.percent,
        muted: device.muted,
    }
}

/// 只重采输入法那一格。
///
/// 切换中英文是「立刻就该看到」的小事件，不值得为它重跑一次 `wpctl` 那种
/// 要启进程的采样，所以主循环收到输入法的唤醒后走这条；其余图标照旧按
/// 3 秒周期走。
pub fn refresh_ime(items: &mut Vec<TrayItem>, modules: &BarModules) {
    if !modules.ime {
        return;
    }
    let fresh = ime();
    match (
        items.iter_mut().find(|item| item.kind == TrayKind::Ime),
        fresh,
    ) {
        (Some(existing), Some(item)) => *existing = item,
        // 输入法刚起来：插在最前面，和 [`read`] 的顺序一致。
        (None, Some(item)) => items.insert(0, item),
        (Some(_), None) => items.retain(|item| item.kind != TrayKind::Ime),
        (None, None) => {}
    }
}

/// 输入法图标：yl-ime 在跑就显示，没在跑就不占位。
///
/// 只读一个状态文件，不启任何外部进程：采样每几秒一次，启进程的成本和
/// 卡住的风险都省掉了。
fn ime() -> Option<TrayItem> {
    let active = crate::ime::state()?;
    Some(TrayItem {
        kind: TrayKind::Ime,
        active,
        level: 0,
        muted: false,
    })
}

/// 网络图标：有线通、无线通、离线三种状态都画出来。
fn network() -> TrayItem {
    let (active, level, wired) = read_network(
        Path::new("/sys/class/net"),
        Path::new("/proc/net/wireless"),
    );
    TrayItem {
        kind: match wired {
            true => TrayKind::NetworkWired,
            false => TrayKind::Network,
        },
        active,
        level,
        muted: false,
    }
}

/// 蓝牙图标：没有适配器的机器上不占位。
fn bluetooth() -> Option<TrayItem> {
    let (present, powered) = read_bluetooth(
        Path::new("/sys/class/bluetooth"),
        Path::new("/sys/class/rfkill"),
    );
    present.then_some(TrayItem {
        kind: TrayKind::Bluetooth,
        active: powered,
        level: 0,
        muted: false,
    })
}

/// 扫描网卡目录，返回（是否联网，无线信号档位，是否走有线）。
fn read_network(net_dir: &Path, wireless: &Path) -> (bool, u8, bool) {
    let Ok(entries) = std::fs::read_dir(net_dir) else {
        return (false, 0, false);
    };
    let mut wired = false;
    let mut wifi = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name == "lo" {
            continue;
        }
        let up = std::fs::read_to_string(path.join("operstate"))
            .map(|text| text.trim() == "up")
            .unwrap_or(false);
        if !up {
            continue;
        }
        if path.join("wireless").exists() {
            wifi.push(name);
        } else if is_ethernet(&path) {
            wired = true;
        }
    }
    if let Some((_, level)) =
        wireless_levels(wireless, &wifi).into_iter().next()
    {
        return (true, level, false);
    }
    (wired, 0, wired)
}

/// `type` 为 1 表示以太网，读不到就当不是。
fn is_ethernet(iface: &Path) -> bool {
    std::fs::read_to_string(iface.join("type"))
        .map(|text| text.trim() == "1")
        .unwrap_or(false)
}

/// 读 `/proc/net/wireless`，只保留已启用无线网卡的信号档位。
fn wireless_levels(
    wireless: &Path,
    interfaces: &[String],
) -> Vec<(String, u8)> {
    let Ok(text) = std::fs::read_to_string(wireless) else {
        return Vec::new();
    };
    parse_wireless(&text)
        .into_iter()
        .filter(|(iface, _)| interfaces.iter().any(|name| name == iface))
        .collect()
}

/// 读蓝牙目录与 rfkill，返回（是否有适配器，是否已开启）。
fn read_bluetooth(bluetooth_dir: &Path, rfkill_dir: &Path) -> (bool, bool) {
    let present = std::fs::read_dir(bluetooth_dir)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false);
    let powered = std::fs::read_dir(rfkill_dir)
        .map(|entries| {
            entries.flatten().any(|entry| {
                let path = entry.path();
                let kind = std::fs::read_to_string(path.join("type"))
                    .map(|text| text.trim() == "bluetooth")
                    .unwrap_or(false);
                // `soft` 为 1 表示被用户关掉，0 表示可用。
                kind && std::fs::read_to_string(path.join("soft"))
                    .map(|text| text.trim() == "0")
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false);
    (present, powered)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modules(network: bool, bluetooth: bool, tray: bool) -> BarModules {
        BarModules {
            window: false,
            media: false,
            metrics: false,
            network,
            audio: false,
            mic: false,
            ime: false,
            tray,
            bluetooth,
            updates: false,
        }
    }

    fn audio_modules(audio: bool, mic: bool) -> BarModules {
        BarModules {
            window: false,
            media: false,
            metrics: false,
            network: false,
            audio,
            mic,
            ime: false,
            tray: false,
            bluetooth: false,
            updates: false,
        }
    }

    #[test]
    fn disabled_modules_produce_no_icons() {
        assert!(read(&modules(false, false, false)).is_empty());
    }

    #[test]
    fn tray_chip_follows_its_switch() {
        let items = read(&modules(false, false, true));
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind, TrayKind::Tray);
    }

    #[test]
    fn audio_and_mic_share_one_icon() {
        // 开关任一为真都只出一个音量图标，两个都开也不会并排两个。
        assert_eq!(read(&audio_modules(true, false)).len(), 1);
        assert_eq!(read(&audio_modules(false, true)).len(), 1);
        let items = read(&audio_modules(true, true));
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind, TrayKind::Audio);
    }
}
