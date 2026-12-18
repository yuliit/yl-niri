//! 空闲动作执行层。
//!
//! `yl-core::idle` 只回答「现在该变暗、锁屏还是挂起」，这里负责把结论变成
//! 副作用：写背光、拉起 `yl-lock`、调 logind。判断与执行分开的理由是判断
//! 最容易写错，而它能在单测里瞬间验证；副作用只能在真机上验证，所以这层
//! 越薄越好。
//!
//! 三个动作的共同点是必须能撤销：变暗要记住原亮度、锁屏由 `yl-lock` 自己
//! 解锁、挂起则不需要撤销（用户还能操作就说明没睡过去）。因此 [`Actor`]
//! 只持有「变暗前的亮度」这一点状态。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use yl_core::config::Power;
use yl_core::idle::Action;
use yl_core::power::{self, Capabilities};

/// 变暗时降到屏幕亮度的百分比。
///
/// 取 15% 而不是 0：写 0 会让部分驱动彻底关掉背光，且恢复时不再响应；
/// 15% 仍能看清轮廓，按任意键即可恢复。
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
    ///
    /// 只看「是否变暗过」而不看调度器报的阶段：变暗可能发生在锁屏之前，
    /// 若按阶段判断就会漏掉变暗的撤销，用户解锁后屏幕会一直停在 15%。锁屏
    /// 由 `yl-lock` 收到输入后自己退出，挂起压根没发生（能触发活动就说明
    /// 系统没睡过去），两者都不需要这里处理。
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
        let binary = sibling_binary("yl-lock").ok_or_else(|| {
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

/// 后台等子进程退出，把它收掉，避免在进程表里留下 `<defunct>`。
fn reap(mut child: std::process::Child) {
    std::thread::spawn(move || {
        let _ = child.wait();
    });
}

/// 取第一个可用的背光设备。
///
/// 多设备（如 `intel_backlight` + `acpi_video0`）时只取第一个：写两个设备的
/// 亮度会让「恢复」出现两次不同的值，而绝大多数机器只有一个真实设备。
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
///
/// 下限固定为 1 而不是 0：写 0 会让部分驱动彻底关闭背光且不再响应，用户
/// 会以为机器已经锁屏或死机。
fn raw_for(max: u32, percent: u32) -> u32 {
    let clamped = percent.clamp(0, 100) as f64 / 100.0;
    ((clamped * max as f64).round() as u32).max(1)
}

/// 找与当前可执行文件同目录的兄弟程序。
///
/// 直接按同目录查找而不是走 `PATH`：workspace 里的 `yld` 与 `yl-lock` 总是
/// 一起构建、一起安装，走 `PATH` 反而可能命中用户环境里另一个版本。
fn sibling_binary(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let candidate = exe.parent()?.join(name);
    candidate.is_file().then_some(candidate)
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
