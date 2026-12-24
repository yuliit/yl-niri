//! 电池状态。解析统一走 `yl_core::power::sysfs`，这里只做展示用的取舍。
//!
//! 采样不缓存：每次调用都读一遍 sysfs 拿当前值，多久问一次由状态栏自己的节
//! 拍决定。

use yl_core::power::sysfs;

/// 一次电池采样。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
}

/// 读电池状态，没有电池（台式机）返回 `None`。
pub fn read() -> Option<Battery> {
    let batteries = sysfs::scan_batteries();
    if batteries.is_empty() {
        return None;
    }
    let snapshot =
        sysfs::summarize(&batteries, sysfs::scan_ac_online(), false, false);
    Some(Battery {
        percent: snapshot.percent,
        charging: snapshot.charging,
    })
}
