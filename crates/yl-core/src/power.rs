//! 电源策略的纯决策层。
//!
//! 这里不读 sysfs、不碰 D-Bus、不调 logind，只接收一份「机器能力 + 当前状态」
//! 的快照，返回「该做什么」。真正的副作用（挂起、锁屏、写背光）由 `yld::power`
//! 执行。这样台式机与笔记本的分岔可以在任何平台上用单测验证。
//!
//! 设计前提：同一份 `config.toml` 要能同时喂给台式机和笔记本，所以默认
//! `profile = "auto"`，由 [`Capabilities`] 探测结果决定走哪套策略。

use serde::{Deserialize, Serialize};

use crate::config::{CriticalAction, LidAction, Power, PowerProfile};

/// 机器具备哪些电源相关硬件。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
pub struct Capabilities {
    /// 有电池（笔记本、UPS 也算）。
    pub battery: bool,
    /// 有可控背光（`/sys/class/backlight` 非空）。
    pub backlight: bool,
    /// 有盖子开关（logind 上报 `Lid` 开关）。
    pub lid: bool,
    /// 有 `platform_profile`（现代 Intel / AMD 笔记本）。
    pub platform_profile: bool,
    /// 支持充电阈值写入。
    pub charge_threshold: bool,
}

impl Capabilities {
    /// 探测结果按能力推断机型：有电池或盖子即视为笔记本。
    ///
    /// 不看 DMI 型号名，因为「一体机 / NUC / 带 UPS 的台式」这些边界情况
    /// 型号名判断必然出错，而能力探测是直接的。
    pub fn form_factor(&self) -> PowerProfile {
        if self.battery || self.lid {
            PowerProfile::Laptop
        } else {
            PowerProfile::Desktop
        }
    }
}

/// 当前电源状态。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
pub struct Snapshot {
    pub on_battery: bool,
    pub percent: u8,
    pub charging: bool,
    pub lid_closed: bool,
    /// 当前有外接显示器在输出。
    pub external_output: bool,
}

/// 对外暴露给 `yl-settings` / `yl-bar` 的完整电源状态。
///
/// 与 [`Snapshot`] 的区别：这里带上探测到的硬件能力与「实际生效的策略」，
/// 界面才能把不适用的开关灰掉（例如台式机上不显示充电上限）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowerState {
    pub snapshot: Snapshot,
    pub capabilities: Capabilities,
    /// 实际生效的机型：`profile = "auto"` 时由能力推断得出。
    pub effective_profile: PowerProfile,
    /// 空闲挂起是否生效（受 `desktop_allow_suspend` 影响）。
    pub idle_suspend_allowed: bool,
    /// 充电上限是否可写。
    pub charge_limit_writable: bool,
}

impl PowerState {
    /// 由配置、能力、快照组装出对外状态。
    pub fn assemble(
        power: &Power,
        caps: &Capabilities,
        snapshot: Snapshot,
    ) -> Self {
        Self {
            snapshot,
            capabilities: *caps,
            effective_profile: effective_profile(power, caps),
            idle_suspend_allowed: suspend_allowed(power, caps),
            charge_limit_writable: charge_limit_supported(power, caps),
        }
    }

    /// 是否是一台笔记本。
    pub fn is_laptop(&self) -> bool {
        self.effective_profile == PowerProfile::Laptop
    }
}

/// `profile = "auto"` 时按能力推断，否则尊重显式设置。
pub fn effective_profile(power: &Power, caps: &Capabilities) -> PowerProfile {
    match power.profile {
        PowerProfile::Auto => caps.form_factor(),
        other => other,
    }
}

/// `yld` 从 logind / sysfs 收到的一次变化。
///
/// 与 [`Snapshot`] 的区别：`PrepareForSleep` 无法从快照推导，只能由
/// logind 的 `PrepareForSleep` 信号直接注入，所以单独成为一种信号。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Signal {
    /// 盖子开合变化。
    Lid { closed: bool },
    /// 供电来源切换。
    PowerSource { on_battery: bool },
    /// 充电状态变化。
    Charging { charging: bool },
    /// 电量百分比变化。
    Percent { percent: u8 },
    /// logind 即将进入/退出休眠，`entering = true` 表示即将睡。
    PrepareForSleep { entering: bool },
}

/// 比较两份快照，只返回真正变化的部分。
///
/// `yld` 每秒轮询 sysfs 会拿到大量重复值，若每次都触发策略就会反复弹通知；
/// 先过这一层差异，策略只在状态真的变了时才跑。
pub fn detect(before: Option<&Snapshot>, after: &Snapshot) -> Vec<Signal> {
    let Some(before) = before else {
        return Vec::new();
    };
    let mut signals = Vec::new();
    if before.lid_closed != after.lid_closed {
        signals.push(Signal::Lid {
            closed: after.lid_closed,
        });
    }
    if before.on_battery != after.on_battery {
        signals.push(Signal::PowerSource {
            on_battery: after.on_battery,
        });
    }
    if before.charging != after.charging {
        signals.push(Signal::Charging {
            charging: after.charging,
        });
    }
    if before.percent != after.percent {
        signals.push(Signal::Percent {
            percent: after.percent,
        });
    }
    signals
}

/// 电量是否刚跌破阈值，只在「越界的那一刻」返回动作。
///
/// 与 [`decide_battery`] 的区别：后者是幂等的（只要还在低电量就返回），
/// 适合渲染状态；本函数用于触发通知，必须防重复，所以只在跨越阈值时返回。
/// 若一步从 20% 掉到 3%，只返回极低电量动作，不会先弹一次低电量。
pub fn entering_thresholds(
    power: &Power,
    before: Option<&Snapshot>,
    after: &Snapshot,
) -> Option<Decision> {
    if !after.on_battery || after.charging {
        return None;
    }
    let before_percent = before.map(|snap| snap.percent).unwrap_or(u8::MAX);
    let critical = power.critical_percent;
    if critical > 0 && before_percent > critical && after.percent <= critical {
        return Some(match power.critical_action {
            CriticalAction::Notify => Decision::NotifyCritical,
            CriticalAction::Suspend => Decision::Suspend,
            CriticalAction::Hibernate => Decision::Hibernate,
            CriticalAction::Shutdown => Decision::Shutdown,
        });
    }
    if before_percent > power.low_percent && after.percent <= power.low_percent
    {
        return Some(Decision::NotifyLow);
    }
    None
}

/// 策略算出的动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// 什么都不做。
    Nothing,
    /// 锁屏（不挂起）。
    Lock,
    Suspend,
    Hibernate,
    Shutdown,
    /// 弹低电量通知。
    NotifyLow,
    /// 弹极低电量通知。
    NotifyCritical,
}

/// 合盖该做什么。
///
/// `Auto` 的规则（对齐主流笔记本的实际体验）：
/// - 接电 + 有外接显示器 → 不挂起（把笔记本当台式主机用，这是最常见的桌面替代场景）；
/// - 接电但没外接显示器 → 锁屏不挂起（合盖后可能还要用，直接睡会打断编译等长任务）；
/// - 用电池 → 挂起（省电是第一优先级）。
pub fn decide_lid(
    power: &Power,
    caps: &Capabilities,
    snap: &Snapshot,
) -> Decision {
    if !snap.lid_closed || !caps.lid {
        return Decision::Nothing;
    }
    match power.lid_action {
        LidAction::Ignore => Decision::Nothing,
        LidAction::Lock => Decision::Lock,
        LidAction::Suspend => Decision::Suspend,
        LidAction::Auto => {
            if !snap.on_battery {
                if snap.external_output {
                    Decision::Nothing
                } else {
                    Decision::Lock
                }
            } else {
                Decision::Suspend
            }
        }
    }
}

/// 低电量该做什么。按百分比从低到高，先判极低电量。
pub fn decide_battery(power: &Power, snap: &Snapshot) -> Decision {
    if !snap.on_battery || snap.charging {
        return Decision::Nothing;
    }
    if power.critical_percent > 0 && snap.percent <= power.critical_percent {
        return match power.critical_action {
            CriticalAction::Notify => Decision::NotifyCritical,
            CriticalAction::Suspend => Decision::Suspend,
            CriticalAction::Hibernate => Decision::Hibernate,
            CriticalAction::Shutdown => Decision::Shutdown,
        };
    }
    if snap.percent <= power.low_percent {
        return Decision::NotifyLow;
    }
    Decision::Nothing
}

/// 空闲超时是否允许挂起。
///
/// 台式机默认不允许：`[idle].suspend_after` 即使被填上也不生效，避免
/// 「照抄笔记本配置后台式机莫名睡过去」。要允许就把 `desktop_allow_suspend`
/// 打开。
pub fn suspend_allowed(power: &Power, caps: &Capabilities) -> bool {
    match power.profile {
        PowerProfile::Laptop => true,
        PowerProfile::Desktop => power.desktop_allow_suspend,
        PowerProfile::Auto => match caps.form_factor() {
            PowerProfile::Desktop => power.desktop_allow_suspend,
            _ => true,
        },
    }
}

/// 电池模式下把空闲时长按比例缩短，返回实际生效的秒数。
///
/// 只有按笔记本策略运行的机器才缩短：台式机即使接了 UPS 上报电池，
/// 也不该因为「电池模式」把空闲超时砍半。
pub fn effective_idle(
    seconds: u32,
    power: &Power,
    snap: &Snapshot,
    caps: &Capabilities,
) -> u32 {
    if seconds == 0 || !snap.on_battery {
        return seconds;
    }
    let laptop = match power.profile {
        PowerProfile::Laptop => true,
        PowerProfile::Desktop => false,
        PowerProfile::Auto => caps.form_factor() == PowerProfile::Laptop,
    };
    if !laptop {
        return seconds;
    }
    let scaled = seconds as u64 * power.battery_idle_scale as u64 / 100;
    scaled.max(1) as u32
}

/// 充电上限是否可写：只有支持阈值的笔记本才提供这个设置。
pub fn charge_limit_supported(power: &Power, caps: &Capabilities) -> bool {
    power.charge_limit > 0 && caps.charge_threshold
}

/// sysfs 读取层：只负责把文件内容变成结构体。
///
/// 放在 `yl-core` 而不是 `yld` 的原因是 `yl-bar` 也要显示电量：两处各自
/// 解析一遍迟早会不一致（例如一处把 `Full` 当充电、另一处不当），所以
/// 统一到这里。真正的副作用只有读文件，路径可注入，便于测试。
pub mod sysfs {
    use super::{Capabilities, Snapshot};
    use std::path::{Path, PathBuf};

    /// `/sys/class/power_supply` 下所有电源设备的父目录。
    pub const SUPPLY_ROOT: &str = "/sys/class/power_supply";
    /// `/sys/class/backlight` 下所有背光设备的父目录。
    pub const BACKLIGHT_ROOT: &str = "/sys/class/backlight";

    /// 电池 `status` 文件的取值。
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub enum ChargeStatus {
        Charging,
        Discharging,
        /// 已充满，视为未在充电：继续算「充电中」会让低电量策略永远不触发。
        Full,
        NotCharging,
        #[default]
        Unknown,
    }

    impl ChargeStatus {
        pub fn parse(raw: &str) -> Self {
            match raw.trim() {
                "Charging" => ChargeStatus::Charging,
                "Discharging" => ChargeStatus::Discharging,
                "Full" => ChargeStatus::Full,
                "Not charging" | "Not Charging" => ChargeStatus::NotCharging,
                _ => ChargeStatus::Unknown,
            }
        }

        /// 是否正在充入电量。`Full` 与 `Not charging` 都返回 `false`。
        pub fn is_charging(self) -> bool {
            matches!(self, ChargeStatus::Charging)
        }
    }

    /// 一块电池的采样。
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Battery {
        pub name: String,
        pub percent: u8,
        pub status: ChargeStatus,
    }

    /// 从 `capacity` 与 `status` 两个文件的内容解析一块电池。
    ///
    /// `capacity` 不可解析时返回 `None`：宁可当没有这块电池，也不要显示
    /// 一个 0% 的假电量去触发关机策略。
    pub fn parse_battery(
        name: &str,
        capacity: &str,
        status: &str,
    ) -> Option<Battery> {
        let percent = capacity.trim().parse::<u8>().ok()?;
        Some(Battery {
            name: name.to_string(),
            percent: percent.min(100),
            status: ChargeStatus::parse(status),
        })
    }

    /// 把多块电池与 AC 状态合成一份快照。
    ///
    /// 多电池机型（部分 ThinkPad）按算术平均：两块 50% 与 100% 得 75%，
    /// 比取最低值更接近真实可用时长。
    pub fn summarize(
        batteries: &[Battery],
        ac_online: Option<bool>,
        lid_closed: bool,
        external_output: bool,
    ) -> Snapshot {
        let percent = if batteries.is_empty() {
            100
        } else {
            let sum: u32 =
                batteries.iter().map(|battery| battery.percent as u32).sum();
            (sum / batteries.len() as u32).min(100) as u8
        };
        let charging =
            batteries.iter().any(|battery| battery.status.is_charging());
        Snapshot {
            on_battery: match ac_online {
                Some(online) => !online,
                // AC 状态未知但有电池时按「用电池」处理：宁可保守省电，
                // 也不要在真的掉电时还开着高性能模式。
                None => !batteries.is_empty(),
            },
            percent,
            charging,
            lid_closed,
            external_output,
        }
    }

    /// 扫描某目录下的电池，读不到的条目直接跳过。
    pub fn scan_batteries_in(root: &Path) -> Vec<Battery> {
        let Ok(entries) = std::fs::read_dir(root) else {
            return Vec::new();
        };
        let mut batteries = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !is_battery_name(&name) {
                continue;
            }
            let path = entry.path();
            let capacity = std::fs::read_to_string(path.join("capacity"))
                .unwrap_or_default();
            let status = std::fs::read_to_string(path.join("status"))
                .unwrap_or_default();
            if let Some(battery) = parse_battery(&name, &capacity, &status) {
                batteries.push(battery);
            }
        }
        batteries.sort_by(|left, right| left.name.cmp(&right.name));
        batteries
    }

    /// 扫描 `/sys/class/power_supply`。
    pub fn scan_batteries() -> Vec<Battery> {
        scan_batteries_in(Path::new(SUPPLY_ROOT))
    }

    /// 是否外接电源在线：任一 `AC*` / `ADP*` / `Mains` 设备的 `online` 为 1。
    pub fn scan_ac_online_in(root: &Path) -> Option<bool> {
        let entries = std::fs::read_dir(root).ok()?;
        let mut found = false;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !is_ac_name(&name) {
                continue;
            }
            found = true;
            let online = std::fs::read_to_string(entry.path().join("online"))
                .unwrap_or_default();
            if online.trim() == "1" {
                return Some(true);
            }
        }
        if found {
            Some(false)
        } else {
            None
        }
    }

    pub fn scan_ac_online() -> Option<bool> {
        scan_ac_online_in(Path::new(SUPPLY_ROOT))
    }

    /// 探测机器具备哪些电源硬件。
    pub fn scan_capabilities() -> Capabilities {
        let supply = Path::new(SUPPLY_ROOT);
        let backlight = Path::new(BACKLIGHT_ROOT);
        let batteries = scan_batteries_in(supply);
        let charge_threshold = batteries
            .iter()
            .any(|battery| has_charge_threshold(supply, &battery.name));
        Capabilities {
            battery: !batteries.is_empty(),
            backlight: dir_has_entries(backlight),
            // 盖子开关是否存在由 logind 上报，sysfs 的 lid 路径机型差异太大，
            // 这里不猜，交给 yld 订阅 logind 后填入。
            lid: false,
            platform_profile: Path::new("/sys/firmware/acpi/platform_profile")
                .exists(),
            charge_threshold,
        }
    }

    /// 读充电上限，返回 `None` 表示该机型不支持。
    pub fn read_charge_limit(supply_root: &Path, name: &str) -> Option<u8> {
        let path = supply_root.join(name).join("charge_control_end_threshold");
        std::fs::read_to_string(path)
            .ok()?
            .trim()
            .parse::<u8>()
            .ok()
    }

    /// 充电上限文件的路径，写回时用。
    pub fn charge_limit_path(supply_root: &Path, name: &str) -> PathBuf {
        supply_root.join(name).join("charge_control_end_threshold")
    }

    fn has_charge_threshold(supply_root: &Path, name: &str) -> bool {
        charge_limit_path(supply_root, name).exists()
    }

    fn dir_has_entries(path: &Path) -> bool {
        std::fs::read_dir(path)
            .map(|mut entries| entries.next().is_some())
            .unwrap_or(false)
    }

    /// `BAT0` / `BAT1` / `battery` 都算电池，`AC` / `ADP1` / `Mains` 不算。
    fn is_battery_name(name: &str) -> bool {
        name.starts_with("BAT") || name.starts_with("battery")
    }

    fn is_ac_name(name: &str) -> bool {
        name.starts_with("AC") || name.starts_with("ADP") || name == "Mains"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn laptop() -> Capabilities {
        Capabilities {
            battery: true,
            backlight: true,
            lid: true,
            platform_profile: true,
            charge_threshold: true,
        }
    }

    fn desktop() -> Capabilities {
        Capabilities::default()
    }

    fn on_battery(percent: u8) -> Snapshot {
        Snapshot {
            on_battery: true,
            percent,
            charging: false,
            lid_closed: false,
            external_output: false,
        }
    }

    fn on_ac(percent: u8, external: bool) -> Snapshot {
        Snapshot {
            on_battery: false,
            percent,
            charging: true,
            lid_closed: false,
            external_output: external,
        }
    }

    fn battery(
        name: &str,
        percent: u8,
        status: sysfs::ChargeStatus,
    ) -> sysfs::Battery {
        sysfs::Battery {
            name: name.into(),
            percent,
            status,
        }
    }

    #[test]
    fn charge_status_parsing_matches_sysfs_values() {
        assert_eq!(
            sysfs::ChargeStatus::parse("Charging\n"),
            sysfs::ChargeStatus::Charging
        );
        assert_eq!(
            sysfs::ChargeStatus::parse("Discharging"),
            sysfs::ChargeStatus::Discharging
        );
        assert_eq!(
            sysfs::ChargeStatus::parse("Full"),
            sysfs::ChargeStatus::Full
        );
        assert_eq!(
            sysfs::ChargeStatus::parse("Not charging"),
            sysfs::ChargeStatus::NotCharging
        );
        assert_eq!(
            sysfs::ChargeStatus::parse("whatever"),
            sysfs::ChargeStatus::Unknown
        );
    }

    #[test]
    fn full_and_not_charging_are_not_counted_as_charging() {
        assert!(sysfs::ChargeStatus::Charging.is_charging());
        assert!(!sysfs::ChargeStatus::Full.is_charging());
        assert!(!sysfs::ChargeStatus::NotCharging.is_charging());
        assert!(!sysfs::ChargeStatus::Unknown.is_charging());
    }

    #[test]
    fn battery_parsing_clamps_and_rejects_garbage() {
        let parsed =
            sysfs::parse_battery("BAT0", "77\n", "Charging\n").unwrap();
        assert_eq!(parsed.percent, 77);
        assert!(parsed.status.is_charging());
        assert_eq!(
            sysfs::parse_battery("BAT0", "150", "Full").unwrap().percent,
            100
        );
        assert!(sysfs::parse_battery("BAT0", "n/a", "Charging").is_none());
    }

    #[test]
    fn summarize_averages_multiple_batteries() {
        let batteries = [
            battery("BAT0", 50, sysfs::ChargeStatus::Discharging),
            battery("BAT1", 100, sysfs::ChargeStatus::Discharging),
        ];
        let snapshot = sysfs::summarize(&batteries, Some(false), false, false);
        assert_eq!(snapshot.percent, 75);
        assert!(snapshot.on_battery);
        assert!(!snapshot.charging);
    }

    #[test]
    fn summarize_desktop_without_battery() {
        let snapshot = sysfs::summarize(&[], Some(true), false, true);
        assert_eq!(snapshot.percent, 100);
        assert!(!snapshot.on_battery);
        assert!(!snapshot.charging);
        assert!(snapshot.external_output);
    }

    #[test]
    fn summarize_unknown_ac_with_battery_assumes_on_battery() {
        let batteries = [battery("BAT0", 30, sysfs::ChargeStatus::Discharging)];
        assert!(sysfs::summarize(&batteries, None, false, false).on_battery);
        assert!(!sysfs::summarize(&[], None, false, false).on_battery);
    }

    #[test]
    fn summarize_any_charging_battery_marks_charging() {
        let batteries = [
            battery("BAT0", 20, sysfs::ChargeStatus::Discharging),
            battery("BAT1", 60, sysfs::ChargeStatus::Charging),
        ];
        assert!(
            sysfs::summarize(&batteries, Some(true), false, false).charging
        );
    }

    #[test]
    fn capability_detection_separates_form_factors() {
        assert_eq!(laptop().form_factor(), PowerProfile::Laptop);
        assert_eq!(desktop().form_factor(), PowerProfile::Desktop);
        let ups_desktop = Capabilities {
            battery: true,
            ..Capabilities::default()
        };
        assert_eq!(
            ups_desktop.form_factor(),
            PowerProfile::Laptop,
            "带 UPS 也按笔记本策略，避免误睡"
        );
    }

    #[test]
    fn lid_on_ac_with_external_output_keeps_running() {
        let power = Power::default();
        let mut snap = on_ac(80, true);
        snap.lid_closed = true;
        assert_eq!(decide_lid(&power, &laptop(), &snap), Decision::Nothing);
    }

    #[test]
    fn lid_on_ac_without_output_locks_only() {
        let power = Power::default();
        let mut snap = on_ac(80, false);
        snap.lid_closed = true;
        assert_eq!(decide_lid(&power, &laptop(), &snap), Decision::Lock);
    }

    #[test]
    fn lid_on_battery_suspends() {
        let power = Power::default();
        let mut snap = on_battery(60);
        snap.lid_closed = true;
        assert_eq!(decide_lid(&power, &laptop(), &snap), Decision::Suspend);
    }

    #[test]
    fn lid_open_never_acts() {
        let power = Power::default();
        let snap = on_battery(60);
        assert_eq!(decide_lid(&power, &laptop(), &snap), Decision::Nothing);
    }

    #[test]
    fn lid_ignored_without_hardware_switch() {
        let power = Power::default();
        let mut snap = on_battery(60);
        snap.lid_closed = true;
        assert_eq!(
            decide_lid(&power, &desktop(), &snap),
            Decision::Nothing,
            "台式机没有盖子开关，合盖事件不该产生动作"
        );
    }

    #[test]
    fn explicit_lid_actions_override_auto() {
        let mut power = Power {
            lid_action: LidAction::Ignore,
            ..Power::default()
        };
        let mut snap = on_battery(60);
        snap.lid_closed = true;
        assert_eq!(decide_lid(&power, &laptop(), &snap), Decision::Nothing);

        power.lid_action = LidAction::Suspend;
        assert_eq!(decide_lid(&power, &laptop(), &snap), Decision::Suspend);
    }

    #[test]
    fn low_battery_notifies_then_critical_fires() {
        let power = Power::default();
        assert_eq!(decide_battery(&power, &on_battery(50)), Decision::Nothing);
        assert_eq!(
            decide_battery(&power, &on_battery(15)),
            Decision::NotifyLow
        );
        assert_eq!(decide_battery(&power, &on_battery(6)), Decision::NotifyLow);
        assert_eq!(
            decide_battery(&power, &on_battery(5)),
            Decision::NotifyCritical
        );
    }

    #[test]
    fn charging_never_triggers_battery_actions() {
        let power = Power::default();
        let mut snap = on_ac(4, false);
        snap.lid_closed = false;
        assert_eq!(
            decide_battery(&power, &snap),
            Decision::Nothing,
            "充电中不报低电量"
        );
    }

    #[test]
    fn critical_action_is_configurable() {
        let power = Power {
            critical_action: CriticalAction::Hibernate,
            ..Power::default()
        };
        assert_eq!(decide_battery(&power, &on_battery(3)), Decision::Hibernate);
    }

    #[test]
    fn disabled_critical_threshold_is_respected() {
        let power = Power {
            critical_percent: 0,
            ..Power::default()
        };
        assert_eq!(decide_battery(&power, &on_battery(1)), Decision::NotifyLow);
    }

    #[test]
    fn desktop_does_not_suspend_on_idle_by_default() {
        let power = Power::default();
        assert!(!suspend_allowed(&power, &desktop()));
        assert!(suspend_allowed(&power, &laptop()));
    }

    #[test]
    fn desktop_can_opt_into_suspend() {
        let power = Power {
            desktop_allow_suspend: true,
            ..Power::default()
        };
        assert!(suspend_allowed(&power, &desktop()));
    }

    #[test]
    fn forced_profile_overrides_capability() {
        let mut power = Power {
            profile: PowerProfile::Desktop,
            ..Power::default()
        };
        assert!(
            !suspend_allowed(&power, &laptop()),
            "强制台式策略时笔记本也不空闲挂起"
        );

        power.profile = PowerProfile::Laptop;
        assert!(
            suspend_allowed(&power, &desktop()),
            "强制笔记本策略时台式机也允许挂起"
        );
    }

    #[test]
    fn battery_shortens_idle_timeouts() {
        let power = Power::default();
        assert_eq!(
            effective_idle(600, &power, &on_battery(50), &laptop()),
            300
        );
        assert_eq!(
            effective_idle(600, &power, &on_ac(50, false), &laptop()),
            600
        );
        assert_eq!(
            effective_idle(0, &power, &on_battery(50), &laptop()),
            0,
            "0 仍表示不触发"
        );
    }

    #[test]
    fn desktop_keeps_idle_timeouts_on_ups_battery() {
        let power = Power {
            profile: PowerProfile::Desktop,
            ..Power::default()
        };
        assert_eq!(
            effective_idle(600, &power, &on_battery(50), &desktop()),
            600
        );

        let auto = Power::default();
        assert_eq!(
            effective_idle(600, &auto, &on_battery(50), &desktop()),
            600,
            "auto + 无电池硬件时不该缩短空闲"
        );
    }

    #[test]
    fn charge_limit_requires_hardware_support() {
        let mut power = Power::default();
        assert!(!charge_limit_supported(&power, &laptop()), "0 表示不限制");
        power.charge_limit = 80;
        assert!(charge_limit_supported(&power, &laptop()));
        assert!(!charge_limit_supported(&power, &desktop()));
    }

    #[test]
    fn effective_profile_resolves_auto_by_capability() {
        let power = Power::default();
        assert_eq!(effective_profile(&power, &laptop()), PowerProfile::Laptop);
        assert_eq!(
            effective_profile(&power, &desktop()),
            PowerProfile::Desktop
        );

        let forced = Power {
            profile: PowerProfile::Desktop,
            ..Power::default()
        };
        assert_eq!(
            effective_profile(&forced, &laptop()),
            PowerProfile::Desktop
        );
    }

    #[test]
    fn power_state_reports_effective_policy() {
        let power = Power::default();
        let state = PowerState::assemble(&power, &laptop(), on_battery(40));
        assert!(state.is_laptop());
        assert!(state.idle_suspend_allowed);
        assert!(!state.charge_limit_writable, "charge_limit = 0 时不可写");

        let state = PowerState::assemble(&power, &desktop(), on_ac(100, false));
        assert!(!state.is_laptop());
        assert!(!state.idle_suspend_allowed, "台式机默认不空闲挂起");
    }

    #[test]
    fn detect_reports_only_real_changes() {
        let before = on_battery(40);
        let mut after = before;
        after.percent = 39;
        let signals = detect(Some(&before), &after);
        assert_eq!(signals, vec![Signal::Percent { percent: 39 }]);

        assert!(
            detect(Some(&before), &before).is_empty(),
            "状态没变就不该产生信号，否则会反复触发策略"
        );
    }

    #[test]
    fn detect_covers_lid_source_and_charging() {
        let before = on_battery(40);
        let mut after = on_ac(40, false);
        after.charging = false;
        after.lid_closed = true;
        let signals = detect(Some(&before), &after);
        assert!(signals.contains(&Signal::PowerSource { on_battery: false }));
        assert!(signals.contains(&Signal::Lid { closed: true }));
    }

    #[test]
    fn first_sample_produces_no_signals() {
        assert!(
            detect(None, &on_battery(40)).is_empty(),
            "首帧没有基准，不该当成「变化」而触发动作"
        );
    }

    #[test]
    fn thresholds_fire_only_once_on_crossing() {
        let power = Power::default();
        assert_eq!(
            entering_thresholds(&power, Some(&on_battery(16)), &on_battery(14)),
            Some(Decision::NotifyLow)
        );
        assert_eq!(
            entering_thresholds(&power, Some(&on_battery(14)), &on_battery(13)),
            None,
            "已经在低电量区，不该再弹一次"
        );
    }

    #[test]
    fn jumping_straight_to_critical_skips_low_notice() {
        let power = Power::default();
        assert_eq!(
            entering_thresholds(&power, Some(&on_battery(20)), &on_battery(3)),
            Some(Decision::NotifyCritical),
            "一步跌到极低电量时只弹极低电量"
        );
    }

    #[test]
    fn rising_above_threshold_does_not_notify() {
        let power = Power::default();
        assert_eq!(
            entering_thresholds(&power, Some(&on_battery(10)), &on_battery(30)),
            None
        );
    }

    #[test]
    fn charging_suppresses_threshold_notifications() {
        let power = Power::default();
        let before = on_ac(16, false);
        let after = on_ac(14, false);
        assert_eq!(entering_thresholds(&power, Some(&before), &after), None);
    }
}
