//! 天气：后台线程定时请求 `wttr.in`，主线程只收快照。
//!
//! 与托盘图标相同，网络请求全部留在独立线程：主循环每帧只读最近一次快照，绝不等待网络。

use std::process::Command;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

/// 拉取地址模板：`%t` 是气温、`%C` 是英文天气描述，`~` 作分隔符。
/// 请求来源的公网 IP 自动定位。
const ENDPOINT: &str = "https://wttr.in/{}?format=%t~%C";

/// 成功之后隔多久再问一次。
const REFRESH: Duration = Duration::from_secs(30 * 60);

/// 失败之后隔多久重试：比正常间隔短，断网恢复后不至于等半小时。
const RETRY: Duration = Duration::from_secs(5 * 60);

/// 单次请求的等待上限。
const TIMEOUT: Duration = Duration::from_secs(10);

/// 天气状况：图标按它选。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Condition {
    Clear,
    PartlyCloudy,
    Cloudy,
    Rain,
    Snow,
    Thunder,
    Fog,
}

impl Condition {
    /// 把服务端的英文描述归到七种状况之一。
    fn from_text(text: &str) -> Self {
        let text = text.to_lowercase();
        if text.contains("thunder") {
            Self::Thunder
        } else if text.contains("snow")
            || text.contains("sleet")
            || text.contains("blizzard")
            || text.contains("ice")
        {
            Self::Snow
        } else if text.contains("rain")
            || text.contains("drizzle")
            || text.contains("shower")
        {
            Self::Rain
        } else if text.contains("fog") || text.contains("mist") {
            Self::Fog
        } else if text.contains("partly")
            || text.contains("scattered")
            || text.contains("patchy cloud")
        {
            Self::PartlyCloudy
        } else if text.contains("cloud") || text.contains("overcast") {
            Self::Cloudy
        } else {
            Self::Clear
        }
    }
}

/// 一帧天气快照。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report {
    pub condition: Condition,
    pub temp: i16,
}

/// 天气线程的把手：只管收快照，丢了就停线程。
pub struct Weather {
    reports: Receiver<Report>,
    stop: Sender<()>,
}

impl Weather {
    /// 起一个后台线程并立即拉取第一次。
    ///
    /// 线程启动时读一次城市：换城市走「停旧线程、起新线程」这条路径，线程内的城市在启动时即固定。
    pub fn spawn(city: &str) -> Self {
        let (report_tx, reports) = mpsc::channel();
        let (stop, stop_rx) = mpsc::channel();
        let city = city.to_string();
        let spawned = thread::Builder::new()
            .name("yl-bar-weather".into())
            .spawn(move || serve(&city, report_tx, stop_rx));
        if let Err(error) = spawned {
            eprintln!("[yl-bar] 启动天气线程失败：{error}");
        }
        Self { reports, stop }
    }

    /// 取出最新的快照；没有新数据时返回 `None`。
    pub fn poll(&self) -> Option<Report> {
        self.reports.try_iter().last()
    }
}

impl Drop for Weather {
    fn drop(&mut self) {
        let _ = self.stop.send(());
    }
}

fn serve(city: &str, reports: Sender<Report>, stop: Receiver<()>) {
    let endpoint = endpoint_for(city);
    loop {
        let wait = match fetch(&endpoint) {
            Some(report) => {
                if reports.send(report).is_err() {
                    return;
                }
                REFRESH
            }
            None => RETRY,
        };
        match stop.recv_timeout(wait) {
            Err(RecvTimeoutError::Timeout) => {}
            _ => return,
        }
    }
}

/// 把城市名拼成请求地址：空格转 `+`，其余字符原样保留（`wttr.in` 认 UTF-8）。
fn endpoint_for(city: &str) -> String {
    let city = city.trim();
    if city.is_empty() {
        return ENDPOINT.replace("{}", "");
    }
    ENDPOINT.replace("{}", &city.replace(' ', "+"))
}

/// 问一次天气；失败（断网、超时、返回不合格式）返回 `None`。
fn fetch(endpoint: &str) -> Option<Report> {
    let mut command = Command::new("curl");
    command.args(["-sS", "--max-time", "8", endpoint]);
    let output = yl_core::proc::output(&mut command, TIMEOUT)?;
    if !output.status.success() {
        return None;
    }
    parse(&String::from_utf8_lossy(&output.stdout))
}

/// 解析 `+3°C~Partly cloudy`。
fn parse(text: &str) -> Option<Report> {
    let line = text.lines().find(|line| !line.trim().is_empty())?;
    let (temp, condition) = line.split_once('~')?;
    Some(Report {
        condition: Condition::from_text(condition),
        temp: parse_temp(temp)?,
    })
}

/// 从 `+3°C` / `-12°C` 里挑出整数，其余字符（正号、度数、单位）丢掉。
fn parse_temp(text: &str) -> Option<i16> {
    let mut digits = String::new();
    for ch in text.chars() {
        match ch {
            '-' | '0'..='9' => digits.push(ch),
            _ => {}
        }
    }
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::{endpoint_for, parse, Condition, Report};

    fn report(temp: i16, condition: Condition) -> Option<Report> {
        Some(Report { condition, temp })
    }

    #[test]
    fn empty_city_falls_back_to_ip_lookup() {
        assert_eq!(endpoint_for(""), "https://wttr.in/?format=%t~%C");
        assert_eq!(endpoint_for("   "), "https://wttr.in/?format=%t~%C");
    }

    #[test]
    fn city_goes_into_the_path_with_spaces_escaped() {
        assert_eq!(endpoint_for("北京"), "https://wttr.in/北京?format=%t~%C");
        assert_eq!(
            endpoint_for("New York"),
            "https://wttr.in/New+York?format=%t~%C"
        );
    }

    #[test]
    fn parses_positive_temperature_and_clear_sky() {
        assert_eq!(parse("+3°C~Sunny"), report(3, Condition::Clear));
        assert_eq!(parse("+21°C~Clear\n"), report(21, Condition::Clear));
    }

    #[test]
    fn parses_negative_temperature() {
        assert_eq!(parse("-12°C~Light snow"), report(-12, Condition::Snow));
    }

    #[test]
    fn partly_cloudy_is_not_mistaken_for_overcast() {
        assert_eq!(
            parse("+9°C~Partly cloudy"),
            report(9, Condition::PartlyCloudy)
        );
        assert_eq!(parse("+9°C~Overcast"), report(9, Condition::Cloudy));
        assert_eq!(parse("+9°C~Cloudy"), report(9, Condition::Cloudy));
    }

    #[test]
    fn rain_snow_thunder_and_fog_are_separated() {
        assert_eq!(
            parse("+9°C~Patchy rain possible"),
            report(9, Condition::Rain)
        );
        assert_eq!(
            parse("+1°C~Moderate or heavy sleet"),
            report(1, Condition::Snow)
        );
        assert_eq!(
            parse("+18°C~Patchy light rain with thunder"),
            report(18, Condition::Thunder)
        );
        assert_eq!(parse("+4°C~Freezing fog"), report(4, Condition::Fog));
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(parse(""), None);
        assert_eq!(parse("Unknown location; please try again"), None);
        assert_eq!(parse("+3°C"), None);
    }
}
