//! 右岛状态图标的采样：输入法、音量、网络、蓝牙。
//!
//! 网络与蓝牙直接读 sysfs / procfs；音量问 `wpctl`（读写逻辑在
//! `yl_core::audio`，与快捷设置的音量行共用一份实现）；输入法问
//! `fcitx5-remote` / `ibus`。读不到时按「不可用」画，而不是让状态栏整块
//! 消失；采样结果带 `PartialEq`，没变化就不重绘。
//!
//! 音量与麦克风合并成一个扬声器图标（与 Win11 一致）：状态栏上只留一个
//! 「当前放多大」的读数，麦克风音量在点开音量面板后单独调，两个图标并排
//! 只会让右岛变宽而信息量不变。

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use yl_core::audio;
use yl_core::generated::BarModules;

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

/// 输入法图标：有输入法框架在跑就显示，没有就不占位。
fn ime() -> Option<TrayItem> {
    let active = ime_state()?;
    Some(TrayItem {
        kind: TrayKind::Ime,
        active,
        level: 0,
        muted: false,
    })
}

/// 当前输入法是否处于中文（激活）状态。
///
/// 先问 fcitx5，再问 ibus；两者都不在就返回 `None`，右岛不留空位。
fn ime_state() -> Option<bool> {
    if let Some(state) = stdout("fcitx5-remote", &[]) {
        return Some(state.trim() == "2");
    }
    if let Some(engine) = stdout("ibus", &["engine"]) {
        return Some(!engine.trim().is_empty());
    }
    None
}

/// 切换输入法激活状态，返回是否切换成功。
pub fn toggle_ime() -> bool {
    stdout("fcitx5-remote", &["-t"]).is_some()
        || stdout("ibus", &["engine"]).is_some()
}

/// 问输入法状态的上限。
///
/// `fcitx5-remote` / `ibus` 都要走 D-Bus，输入法进程卡住时它们会一直等。
/// 状态栏每几秒采样一次，卡一次就是整条栏冻住，点击自然也没反应。
const IME_TIMEOUT: Duration = Duration::from_secs(1);

/// 跑一个命令并拿 stdout；命令不存在、失败或超时都返回 `None`。
fn stdout(program: &str, args: &[&str]) -> Option<String> {
    let mut command = Command::new(program);
    command.args(args);
    let output = yl_core::proc::output(&mut command, IME_TIMEOUT)?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).to_string())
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

/// 解析 `/proc/net/wireless`：跳过两行表头，取链路质量列。
fn parse_wireless(text: &str) -> Vec<(String, u8)> {
    text.lines()
        .skip(2)
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let iface = fields.next()?.trim_end_matches(':').to_string();
            let quality: f32 =
                fields.nth(1)?.trim_end_matches('.').parse().ok()?;
            Some((iface, signal_level(quality)))
        })
        .collect()
}

/// 链路质量（常见满格 70）折算成 0..=4 档。
fn signal_level(quality: f32) -> u8 {
    if quality <= 0.0 {
        return 0;
    }
    let share = (quality / 70.0).clamp(0.0, 1.0);
    (share * 4.0).ceil().clamp(1.0, 4.0) as u8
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
    fn wireless_quality_maps_to_four_bars() {
        assert_eq!(signal_level(0.0), 0);
        assert_eq!(signal_level(1.0), 1);
        assert_eq!(signal_level(20.0), 2);
        assert_eq!(signal_level(40.0), 3);
        assert_eq!(signal_level(70.0), 4);
        // 超过满格也封顶在 4，不会画出第五道弧。
        assert_eq!(signal_level(120.0), 4);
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

    #[test]
    fn parse_wireless_skips_header_lines() {
        let text = "Inter-| sta-|   Quality        |   Discarded packets\n\
                    face | tus | link level noise |  nwid  crypt   frag  retry   misc\n\
                    wlan0: 0000   62.  -49.  -256        0      0      0      0        0\n\
                    wlan1: 0000    0.  -100.  -256       0      0      0      0        0\n";
        let levels = parse_wireless(text);
        assert_eq!(levels.len(), 2);
        assert_eq!(levels[0].0, "wlan0");
        assert_eq!(levels[0].1, 4);
        assert_eq!(levels[1].1, 0);
    }
}
