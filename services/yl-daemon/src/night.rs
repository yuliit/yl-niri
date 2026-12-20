//! 夜间色温的动作层。
//!
//! `yl-core::night` 只算增益，这里负责把「开/关 + 色温」落到合成器的 gamma
//! 表上，并在关闭时恢复原色。与空闲动作层同样的分工：判断逻辑尽量少，副作
//! 用集中在一处。
//!
//! 恢复走「写中性色温」而不是保存原始 gamma 表：中性色温的表就是恒等映射，
//! 效果与硬件默认值一致，还省掉一份与驱动相关的状态。真要拿回驱动自己的
//! 校准表，销毁控制对象也能让合成器还原，但那样会让「关掉色温」这件事变得
//! 依赖对象生命周期，不如直接写表可靠。

use yl_core::config::Night;
use yl_core::night::NEUTRAL;
use yl_wayland::{App, Error};

/// 色温动作的执行者。
#[derive(Default)]
pub struct Actor {
    /// 合成器是否支持 gamma 控制。不支持时只报一次，之后静默跳过，避免每次
    /// 重载配置都刷一条同样的错误。
    unsupported: bool,
    /// 最近一次实际写入的色温；`None` 表示当前是原色。
    applied: Option<u32>,
}

impl Actor {
    pub fn new() -> Self {
        Self::default()
    }

    /// 按配置应用色温，返回一句可以直接记进日志的结果。
    pub fn apply(
        &mut self,
        night: &Night,
        app: &mut App,
    ) -> Result<String, String> {
        if self.unsupported {
            return Ok(String::new());
        }
        let desired = if night.enabled {
            Some(night.temp)
        } else {
            None
        };
        if desired == self.applied {
            return Ok(String::new());
        }
        let kelvin = desired.unwrap_or(NEUTRAL);
        match app.set_gamma(kelvin) {
            Ok(()) => {
                self.applied = desired;
                Ok(match desired {
                    Some(temp) => format!("色温已设为 {temp}K"),
                    None => String::from("色温已恢复"),
                })
            }
            Err(error) => {
                if matches!(error, Error::MissingGlobal(_)) {
                    // 启动瞬间 output 还没枚举完，gamma 控制对象自然还没建，
                    // 报的是同一个「缺少全局对象」。这是时序而不是能力问题：
                    // 标记成不支持会让整场会话都失去暖色，所以只静默等下一次
                    // output 变化重发。真正不支持时 output 已经在了，照常标记。
                    if app.outputs().is_empty() {
                        return Ok(String::new());
                    }
                    self.unsupported = true;
                    // 全局对象缺失和「这块屏回 failed」都落到这里，都是能力
                    // 问题：说清楚比抛协议名更有用，之后静默跳过。
                    return Err(String::from(
                        "这块屏不支持 gamma 调色，夜间色温已停用",
                    ));
                }
                Err(format!("设置色温失败：{error}"))
            }
        }
    }

    /// 强制重写一遍当前配置的色温。
    ///
    /// output 列表变化后要用它：新接入的屏有自己的 gamma 控制对象，必须重发
    /// 表才会被调色，而「配置没变」的短路判断会把这个机会挡掉。
    pub fn reapply(
        &mut self,
        night: &Night,
        app: &mut App,
    ) -> Result<String, String> {
        self.applied = None;
        self.apply(night, app)
    }

    /// 退出前恢复原色。合成器在控制对象销毁时会自行还原，这里只是让「yld
    /// 重启」的间隙屏幕不会停在偏色状态。
    pub fn restore(&mut self, app: &mut App) -> Result<(), String> {
        if self.applied.is_none() {
            return Ok(());
        }
        app.set_gamma(NEUTRAL)
            .map_err(|error| format!("恢复色温失败：{error}"))?;
        self.applied = None;
        Ok(())
    }
}
