//! 空闲动作执行层。
//!
//! `yl-core::idle` 只回答「现在该变暗、锁屏还是挂起」，这里负责把结论变成实际动作：
//! 调亮度、拉锁屏、发挂起请求。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use yl_core::config::Power;
use yl_core::idle::Action;
use yl_core::power::{self, Capabilities};
use yl_core::proc::{reap, sibling};

/// 变暗时降到屏幕亮度的百分比。
const DIM_PERCENT: u32 = 15;

/// 空闲动作的执行者。
#[derive(Default)]
pub struct Actor {
    /// 变暗前的亮度百分比；`None` 表示当前没有处于变暗状态。
    dimmed: Option<u32>,
}

impl Actor {
    pub fn new() -> Self {
        Self::default()
    }

    /// 执行一个动作，返回一句可以直接记进日志的结果。
    pub fn apply(
        &mut self,
        action: Action,
        power: &Power,
        caps: &Capabilities,
    ) -> Result<String, String> {
        match action {
            Action::Dim => self.dim(),
            Action::Lock => self.lock(),
            Action::Suspend => {
                if !power::suspend_allowed(power, caps) {
                    return Err(String::from(
                        "台式机默认不空闲挂起（[power].desktop_allow_suspend 可放开）",
                    ));
                }
                self.suspend()
            }
        }
    }

    /// 用户恢复活动时撤销动作。
    pub fn restore(&mut self) -> Result<String, String> {
        self.undim()
    }

    fn dim(&mut self) -> Result<String, String> {
        let dir = backlight_dir()
            .ok_or_else(|| String::from("没有可用的背光设备，无法变暗"))?;
        let percent = read_percent(&dir)
            .ok_or_else(|| format!("读取 {} 亮度失败", dir.display()))?;
        // 只记第一次的值：连续两次变暗（例如改配置后重新触发）不能把
        // 「已经变暗的亮度」当成原始亮度存下来。
        if self.dimmed.is_none() {
            self.dimmed = Some(percent);
        }
        write_percent(&dir, DIM_PERCENT)?;
        Ok(format!("屏幕已变暗至 {DIM_PERCENT}%"))
    }

    fn undim(&mut self) -> Result<String, String> {
        let Some(previous) = self.dimmed.take() else {
            return Ok(String::new());
        };
        let dir = backlight_dir()
            .ok_or_else(|| String::from("背光设备已消失，无法恢复亮度"))?;
        write_percent(&dir, previous)?;
        Ok(format!("亮度已恢复到 {previous}%"))
    }

    fn lock(&mut self) -> Result<String, String> {
        let binary = sibling("yl-lock").ok_or_else(|| {
            String::from("未找到 yl-lock，请先构建 workspace")
        })?;
        let child = Command::new(binary)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("拉起 yl-lock 失败：{error}"))?;
        reap(child);
        Ok(String::from("已拉起锁屏"))
    }

    fn suspend(&mut self) -> Result<String, String> {
        // 用 spawn 而不是 status：`systemctl suspend` 会一直挂到系统唤醒之后
        // 才返回，同步等待会把整个事件循环卡住一整个睡眠周期。
        let child = Command::new("systemctl")
            .arg("suspend")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("调用 systemctl suspend 失败：{error}"))?;
        reap(child);
        Ok(String::from("已请求挂起"))
    }
}

/// 取第一个可用的背光设备。
fn backlight_dir() -> Option<PathBuf> {
    fs::read_dir("/sys/class/backlight")
        .ok()?
        .flatten()
        .next()
        .map(|entry| entry.path())
}

fn read_percent(dir: &Path) -> Option<u32> {
    let max = read_u32(&dir.join("max_brightness"))?;
    let current = read_u32(&dir.join("brightness"))?;
    if max == 0 {
        return None;
    }
    Some(percent_of(max, current))
}

fn write_percent(dir: &Path, percent: u32) -> Result<(), String> {
    let path = dir.join("max_brightness");
    let max = read_u32(&path)
        .ok_or_else(|| format!("读取 {} 失败", path.display()))?;
    if max == 0 {
        return Err(String::from("背光最大值为 0，无法换算"));
    }
    let target = dir.join("brightness");
    fs::write(&target, raw_for(max, percent).to_string()).map_err(|error| {
        format!(
            "写入 {} 失败：{error}（需要 udev 权限规则）",
            target.display()
        )
    })
}

fn read_u32(path: &Path) -> Option<u32> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// 背光原始值换算成百分比。
fn percent_of(max: u32, raw: u32) -> u32 {
    if max == 0 {
        return 0;
    }
    ((raw as f64 / max as f64) * 100.0).round() as u32
}

/// 百分比换算成背光原始值。
fn raw_for(max: u32, percent: u32) -> u32 {
    let clamped = percent.clamp(0, 100) as f64 / 100.0;
    ((clamped * max as f64).round() as u32).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_never_reaches_zero() {
        assert_eq!(raw_for(1000, 0), 1);
        assert_eq!(raw_for(1000, 1), 10);
        assert_eq!(raw_for(1000, 15), 150);
        assert_eq!(raw_for(1000, 100), 1000);
        assert_eq!(raw_for(1000, 200), 1000);
    }

    #[test]
    fn percent_rounds_to_nearest() {
        assert_eq!(percent_of(1000, 150), 15);
        assert_eq!(percent_of(1000, 149), 15);
        assert_eq!(percent_of(0, 100), 0);
    }

    #[test]
    fn percent_and_raw_roundtrip() {
        for percent in 1..=100 {
            assert_eq!(percent_of(1000, raw_for(1000, percent)), percent);
        }
    }
}
