//! 网络快照：网卡名、连接状态、IP 地址。
//!
//! 网卡与连接状态读 sysfs，和状态栏的采样用同一份事实来源；地址走
//! `ip -o addr show`——IPv4 地址不在 sysfs 里，而面板只在打开时取一次
//! 快照，一次 exec 比再绑一套 netlink 划算。`ip` 不在时只是少了地址，
//! 网卡列表照常显示。

use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

use yl_core::proc;

/// 本地 `ip` 查询的上限：只读一次 netlink，正常都是毫秒级。
const IP_TIMEOUT: Duration = Duration::from_secs(1);

/// `nmcli` 查询的上限。
///
/// NetworkManager 忙的时候 `nmcli` 会一直等 D-Bus 回应，没有上限的话面板
/// 的主循环就陪着它一起卡住——用户看到的是「点哪个组件都没反应」。
const NMCLI_READ_TIMEOUT: Duration = Duration::from_secs(3);

/// 写入连接配置的上限：modify 只是写一份 profile，很快。
const NMCLI_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// 激活连接的上限：要等关联与 DHCP，比查询慢得多。
const NMCLI_UP_TIMEOUT: Duration = Duration::from_secs(20);

/// 扫描热点的上限：`--rescan yes` 要把每个信道扫一遍。
const NMCLI_SCAN_TIMEOUT: Duration = Duration::from_secs(15);

/// 连接热点的上限：关联、四次握手、DHCP 全在里面。
const NMCLI_CONNECT_TIMEOUT: Duration = Duration::from_secs(45);

/// 跑一条命令并收下输出，超时按「没拿到结果」处理。
fn output(command: &mut Command, timeout: Duration) -> Option<Output> {
    proc::output(command, timeout)
}

/// 只要 stdout 文本；失败或超时返回空串。
fn stdout_text(command: &mut Command, timeout: Duration) -> String {
    output(command, timeout)
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        .unwrap_or_default()
}

/// 地址族。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    V4,
    V6,
}

/// 一条地址，`text` 形如 `10.0.2.15/24`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Addr {
    pub family: Family,
    pub text: String,
}

/// 一块网卡。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interface {
    pub name: String,
    pub wireless: bool,
    pub up: bool,
    /// 无线信号档位 0..=4，有线恒为 0。
    pub level: u8,
    /// NetworkManager 里对应的连接名，改配置时按它定位。
    pub connection: Option<String>,
    /// 内核路由表里的默认网关；没有路由（未连接）时为空。
    pub gateway: Option<String>,
    pub addrs: Vec<Addr>,
}

impl Interface {
    /// 主行显示的地址：优先 IPv4，没有就退到 IPv6。
    pub fn primary(&self) -> Option<&str> {
        self.addrs
            .iter()
            .find(|addr| addr.family == Family::V4)
            .or_else(|| self.addrs.first())
            .map(|addr| addr.text.as_str())
    }

    /// 副行显示的地址：另一族的第一条。
    pub fn secondary(&self) -> Option<&str> {
        let primary = self.primary()?;
        self.addrs
            .iter()
            .map(|addr| addr.text.as_str())
            .find(|text| *text != primary)
    }
}

/// 一帧网络快照。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Network {
    pub interfaces: Vec<Interface>,
    /// 采样失败时的说明；`None` 表示读到了。
    pub error: Option<String>,
}

/// 扫描到的一个热点。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wifi {
    pub ssid: String,
    /// 信号档位 0..=4，和状态栏扇形同一口径。
    pub level: u8,
    /// 加密方式，`nmcli` 原样返回；空串表示开放网络。
    pub security: String,
    pub connected: bool,
}

impl Wifi {
    /// 需要密码才能连。
    pub fn secured(&self) -> bool {
        !self.security.is_empty()
    }

    /// 副行说明：已连接优先，其次加密方式，最后标开放。
    pub fn summary(&self) -> String {
        let security = match self.security.is_empty() {
            true => String::from("开放网络"),
            false => self.security.clone(),
        };
        match self.connected {
            true => format!("已连接 · {security}"),
            false => security,
        }
    }
}

/// 扫描某块无线网卡的周边热点。
///
/// 强制重扫（`--rescan yes`）：用户打开面板就是想看「现在有什么网」，
/// 拿缓存列表等于让他对着几分钟前的状态做决定。
pub fn scan_wifi(device: &str) -> Vec<Wifi> {
    let mut command = Command::new("nmcli");
    command.args([
        "-t",
        "-f",
        "SSID,SIGNAL,SECURITY,ACTIVE",
        "device",
        "wifi",
        "list",
        "ifname",
        device,
        "--rescan",
        "yes",
    ]);
    let Some(output) = output(&mut command, NMCLI_SCAN_TIMEOUT) else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    parse_wifi(&String::from_utf8_lossy(&output.stdout))
}

/// 连接一个热点。
///
/// 开放网络不带 `password` 参数：给 nmcli 传空密码反而会被当成密钥错误。
pub fn connect_wifi(
    device: &str,
    ssid: &str,
    password: Option<&str>,
) -> Result<(), String> {
    let mut connect = Command::new("nmcli");
    connect.args(["device", "wifi", "connect"]).arg(ssid);
    if let Some(password) = password {
        connect.arg("password").arg(password);
    }
    connect.args(["ifname", device]);

    let out = output(&mut connect, NMCLI_CONNECT_TIMEOUT)
        .ok_or_else(|| String::from("nmcli 连接超时"))?;
    if !out.status.success() {
        return Err(first_line(&out.stderr, "连接失败"));
    }
    Ok(())
}

/// 把 `nmcli -t` 的一行切成字段。
///
/// `-t` 模式下字段用冒号分隔，字段内的冒号与反斜杠会被转义成 `\:` `\\`，
/// SSID 里带冒号（例如「公司:5G」）必须按转义切，否则会把名字切碎。
fn nmcli_fields(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut escaped = false;
    for ch in line.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            ':' => fields.push(std::mem::take(&mut current)),
            _ => current.push(ch),
        }
    }
    fields.push(current);
    fields
}

/// 解析 `nmcli ... device wifi list` 的输出。
///
/// 同一个 SSID 往往对应多个 BSSID（一台路由器的 2.4G 与 5G），列表里
/// 只留一条：取最强信号、已连接优先，否则用户会看到一串同名热点。
fn parse_wifi(text: &str) -> Vec<Wifi> {
    let mut out: Vec<Wifi> = Vec::new();
    for line in text.lines() {
        let fields = nmcli_fields(line);
        if fields.len() < 4 {
            continue;
        }
        let ssid = fields[0].trim();
        // 隐藏网络没有 SSID，列表里显示成一堆空行没有意义。
        if ssid.is_empty() {
            continue;
        }
        let signal: f32 = fields[1].trim().parse().unwrap_or(0.0);
        let level = percent_level(signal);
        let security = fields[2].trim().to_string();
        let connected = fields[3].trim() == "yes";
        if let Some(existing) = out.iter_mut().find(|wifi| wifi.ssid == ssid) {
            existing.level = existing.level.max(level);
            existing.connected |= connected;
            if existing.security.is_empty() {
                existing.security = security;
            }
            continue;
        }
        out.push(Wifi {
            ssid: ssid.to_string(),
            level,
            security,
            connected,
        });
    }
    // 已连接的排最前，其余按信号强弱，同档按名字，列表顺序才稳定。
    out.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| b.level.cmp(&a.level))
            .then_with(|| a.ssid.cmp(&b.ssid))
    });
    out
}

/// 信号百分比（0..=100）折算成 0..=4 档。
fn percent_level(percent: f32) -> u8 {
    if percent <= 0.0 {
        return 0;
    }
    let share = (percent / 100.0).clamp(0.0, 1.0);
    (share * 4.0).ceil().clamp(1.0, 4.0) as u8
}

/// 采集一帧快照。
pub fn read() -> Network {
    let text = stdout_text(
        Command::new("ip").args(["-o", "addr", "show"]),
        IP_TIMEOUT,
    );
    let routes = stdout_text(
        Command::new("ip").args(["route", "show", "default"]),
        IP_TIMEOUT,
    );
    let wireless =
        std::fs::read_to_string("/proc/net/wireless").unwrap_or_default();
    let mut net = snapshot(
        Path::new("/sys/class/net"),
        &text,
        parse_wireless(&wireless),
    );
    // 默认网关只在路由表里有，`ip addr` 看不到，单独补一遍。
    let gateways = parse_gateways(&routes);
    for iface in &mut net.interfaces {
        iface.gateway = gateways
            .iter()
            .find(|(device, _)| *device == iface.name)
            .map(|(_, gateway)| gateway.clone());
    }
    // 连接名只能从 NetworkManager 拿，sysfs 里没有，单独补一遍。
    let links = nmcli_links();
    for iface in &mut net.interfaces {
        iface.connection = links
            .iter()
            .find(|(device, _)| *device == iface.name)
            .map(|(_, name)| name.clone());
    }
    net
}

/// `nmcli -t -f DEVICE,CONNECTION device status` 的「网卡 → 连接名」映射。
///
/// 没装 NetworkManager 或查询失败时返回空表，面板照样显示地址，只是改配置
/// 那一步会提示不可用。
fn nmcli_links() -> Vec<(String, String)> {
    let mut command = Command::new("nmcli");
    command.args(["-t", "-f", "DEVICE,CONNECTION", "device", "status"]);
    let Some(output) = output(&mut command, NMCLI_READ_TIMEOUT) else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    parse_links(&String::from_utf8_lossy(&output.stdout))
}

/// 解析 `nmcli` 的冒号分隔输出；`--` 表示这块网卡没有活动连接。
fn parse_links(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let (device, name) = line.split_once(':')?;
            // 连接名里可能含冒号，用 split_once 只切第一个。
            let name = name.trim();
            if name.is_empty() || name == "--" {
                return None;
            }
            Some((device.trim().to_string(), name.to_string()))
        })
        .collect()
}

/// 解析 `ip route show default`：`default via 10.0.2.2 dev enp0s3 ...`。
///
/// 一块网卡可能有多条默认路由（策略路由），取第一条，和 `ip addr` 只报
/// 主地址的口径一致。
fn parse_gateways(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        if fields.next() != Some("default") {
            continue;
        }
        let mut gateway = None;
        let mut device = None;
        while let Some(field) = fields.next() {
            match field {
                "via" => gateway = fields.next(),
                "dev" => device = fields.next(),
                _ => {}
            }
        }
        let (Some(gateway), Some(device)) = (gateway, device) else {
            continue;
        };
        if out.iter().any(|(name, _)| name == device) {
            continue;
        }
        out.push((device.to_string(), gateway.to_string()));
    }
    out
}

/// 应用一份 IPv4 配置：改 NetworkManager 连接，再重新激活它。
///
/// 走 `nmcli` 而不是直接 `ip addr`：前者由 polkit 授权，普通用户点一下就
/// 生效，后者要 root。字段格式由调用方校验过。
pub fn apply(connection: &str, change: &IpChange<'_>) -> Result<(), String> {
    let mut modify = Command::new("nmcli");
    modify.args(["connection", "modify", connection]);
    match change.automatic {
        true => {
            // 自动分配要显式清掉静态地址与网关，否则 nmcli 会留着上一份，
            // 下次切回自动仍然是老地址。
            modify.args(["ipv4.method", "auto"]);
            modify.args(["ipv4.addresses", ""]);
            modify.args(["ipv4.gateway", ""]);
        }
        false => {
            modify.args(["ipv4.method", "manual"]);
            modify.arg("ipv4.addresses").arg(change.address);
            // 网关留空要显式清掉，否则旧网关会留着，路由就还是老样子。
            modify.arg("ipv4.gateway").arg(change.gateway);
        }
    }
    // DNS 留空表示沿用 DHCP 下发的那两个；一旦自己填了就必须
    // `ignore-auto-dns yes`，否则 DHCP 的 DNS 会盖在上面。
    let dns = change.dns.join(" ");
    modify.args(["ipv4.dns", &dns]);
    modify.args([
        "ipv4.ignore-auto-dns",
        match dns.is_empty() {
            true => "no",
            false => "yes",
        },
    ]);

    let out = output(&mut modify, NMCLI_WRITE_TIMEOUT)
        .ok_or_else(|| String::from("nmcli 修改超时"))?;
    if !out.status.success() {
        return Err(first_line(&out.stderr, "nmcli 修改失败"));
    }

    // 改完立刻重新激活，新地址才会真正落到网卡上。
    let mut up = Command::new("nmcli");
    up.args(["connection", "up", connection]);
    let out = output(&mut up, NMCLI_UP_TIMEOUT)
        .ok_or_else(|| String::from("nmcli 激活超时"))?;
    if !out.status.success() {
        return Err(first_line(&out.stderr, "nmcli 激活失败"));
    }
    Ok(())
}

/// 一次要写进 NetworkManager 的 IPv4 配置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IpChange<'a> {
    /// `true` 表示自动（DHCP），地址三项会被清空。
    pub automatic: bool,
    /// 已带前缀的地址，形如 `192.168.1.10/24`。
    pub address: &'a str,
    pub gateway: &'a str,
    /// 空的表表示沿用 DHCP 下发的 DNS。
    pub dns: &'a [String],
}

/// 一条连接在 NetworkManager 里现有的 IPv4 配置，用来预填编辑页。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IpSettings {
    /// `ipv4.method` 是 auto（DHCP）还是 manual。
    pub automatic: bool,
    /// 静态地址，形如 `192.168.1.10/24`。
    pub address: Option<String>,
    pub gateway: String,
    /// 首选、备用 DNS；空的表示沿用 DHCP 下发的那两个。
    pub dns: Vec<String>,
}

impl Default for IpSettings {
    /// 读不到配置时按「自动」起步：绝大多数机器靠 DHCP 拿地址，从手动起步
    /// 会让人对着一个空地址框，一提交就把网卡写成没地址。
    fn default() -> Self {
        Self {
            automatic: true,
            address: None,
            gateway: String::new(),
            dns: Vec::new(),
        }
    }
}

/// 读一条连接的现有 IPv4 配置。
///
/// 编辑页要从这里预填，用户才看得到「现在是自动还是手动、地址网关 DNS 各是
/// 什么」，而不是对着一张空表猜。查询失败返回 `None`，调用方退回用网卡上
/// 的实时地址预填。
pub fn settings(connection: &str) -> Option<IpSettings> {
    let mut command = Command::new("nmcli");
    command.args([
        "-t",
        "-f",
        "ipv4.method,ipv4.addresses,ipv4.gateway,ipv4.dns",
        "connection",
        "show",
        connection,
    ]);
    let output = output(&mut command, NMCLI_READ_TIMEOUT)?;
    if !output.status.success() {
        return None;
    }
    Some(parse_settings(&String::from_utf8_lossy(&output.stdout)))
}

/// 解析 `nmcli -t ... connection show` 的 `键:值` 行。
fn parse_settings(text: &str) -> IpSettings {
    let mut settings = IpSettings {
        automatic: true,
        ..IpSettings::default()
    };
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "ipv4.method" => settings.automatic = value == "auto",
            "ipv4.addresses" => {
                // 多个地址用逗号分隔，编辑页只认第一个，和 `ip addr` 取主
                // 地址是同一口径。
                settings.address = value
                    .split(',')
                    .map(str::trim)
                    .find(|part| !part.is_empty())
                    .map(str::to_string);
            }
            "ipv4.gateway" => settings.gateway = value.to_string(),
            "ipv4.dns" => {
                settings.dns = value
                    .split([',', ' '])
                    .map(str::trim)
                    .filter(|part| !part.is_empty())
                    .map(str::to_string)
                    .collect();
            }
            _ => {}
        }
    }
    settings
}

/// 取 stderr 的第一行非空内容，作为给用户看的失败原因。
fn first_line(stderr: &[u8], fallback: &str) -> String {
    String::from_utf8_lossy(stderr)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| fallback.to_string())
}

/// 由网卡目录、`ip` 输出、无线档位拼出一帧快照，便于单测喂固定输入。
pub fn snapshot(
    net_dir: &Path,
    addr_text: &str,
    levels: Vec<(String, u8)>,
) -> Network {
    let Ok(entries) = std::fs::read_dir(net_dir) else {
        return Network {
            interfaces: Vec::new(),
            error: Some(String::from("读不到 /sys/class/net")),
        };
    };
    let addrs = parse_addrs(addr_text);
    let mut interfaces = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name == "lo" {
            continue;
        }
        let path = entry.path();
        let up = std::fs::read_to_string(path.join("operstate"))
            .map(|text| text.trim() == "up")
            .unwrap_or(false);
        let wireless = path.join("wireless").exists();
        let level = levels
            .iter()
            .find(|(iface, _)| *iface == name)
            .map(|(_, level)| *level)
            .unwrap_or(0);
        let addrs = addrs
            .iter()
            .filter(|(iface, _)| *iface == name)
            .map(|(_, addr)| addr.clone())
            .collect();
        interfaces.push(Interface {
            name,
            wireless,
            up,
            level,
            connection: None,
            gateway: None,
            addrs,
        });
    }
    // 已连上的排前面：面板第一行就是当前在用的那块网卡。
    interfaces
        .sort_by(|a, b| b.up.cmp(&a.up).then_with(|| a.name.cmp(&b.name)));
    Network {
        interfaces,
        error: None,
    }
}

/// 解析 `ip -o addr show` 的每一行：`2: enp0s3 inet 10.0.2.15/24 ...`。
fn parse_addrs(text: &str) -> Vec<(String, Addr)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let (Some(_index), Some(name), Some(family), Some(addr)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        // 虚拟网卡的 peer 会写成 `eth0@if7`，只留本体名字。
        let name = name.split('@').next().unwrap_or(name).to_string();
        let family = match family {
            "inet" => Family::V4,
            "inet6" => Family::V6,
            _ => continue,
        };
        // 链路本地地址（fe80::）只在本机一跳内有效，面板里显示纯属噪音。
        if family == Family::V6 && addr.starts_with("fe80:") {
            continue;
        }
        out.push((
            name,
            Addr {
                family,
                text: addr.to_string(),
            },
        ));
    }
    out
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

/// 链路质量（常见满格 70）折算成 0..=4 档，与状态栏的扇形口径一致。
fn signal_level(quality: f32) -> u8 {
    if quality <= 0.0 {
        return 0;
    }
    let share = (quality / 70.0).clamp(0.0, 1.0);
    (share * 4.0).ceil().clamp(1.0, 4.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    const IP_OUT: &str = "1: lo    inet 127.0.0.1/8 scope host lo\\       valid_lft forever preferred_lft forever
2: enp0s3    inet 10.0.2.15/24 brd 10.0.2.255 scope global dynamic enp0s3\\       valid_lft 86369sec preferred_lft 86369sec
2: enp0s3    inet6 fe80::a00:27ff:fe4e:66a1/64 scope link \\       valid_lft forever preferred_lft forever
3: wlp2s0    inet6 2001:db8::5/64 scope global \\       valid_lft forever preferred_lft forever";

    fn addrs() -> Vec<(String, Addr)> {
        parse_addrs(IP_OUT)
    }

    #[test]
    fn parses_addresses_per_interface() {
        let found = addrs();
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].0, "lo");
        assert_eq!(found[0].1.family, Family::V4);
        assert_eq!(found[1].0, "enp0s3");
        assert_eq!(found[1].1.text, "10.0.2.15/24");
        assert_eq!(found[2].1.family, Family::V6);
    }

    #[test]
    fn drops_link_local_v6() {
        // 上面那条 fe80:: 不该出现在结果里。
        assert!(!addrs()
            .iter()
            .any(|(_, addr)| addr.text.starts_with("fe80:")));
    }

    #[test]
    fn strips_peer_suffix() {
        let found = parse_addrs(
            "9: eth0@if7    inet 192.168.1.9/24 scope global eth0\\       valid_lft forever",
        );
        assert_eq!(found[0].0, "eth0");
    }

    #[test]
    fn primary_prefers_v4_then_falls_back() {
        let iface = Interface {
            name: "wlp2s0".into(),
            wireless: true,
            up: true,
            level: 3,
            connection: Some("home".into()),
            gateway: Some("192.168.1.1".into()),
            addrs: vec![
                Addr {
                    family: Family::V6,
                    text: "2001:db8::5/64".into(),
                },
                Addr {
                    family: Family::V4,
                    text: "192.168.1.9/24".into(),
                },
            ],
        };
        assert_eq!(iface.primary(), Some("192.168.1.9/24"));
        assert_eq!(iface.secondary(), Some("2001:db8::5/64"));
    }

    #[test]
    fn missing_dir_reports_error() {
        let net = snapshot(Path::new("/nonexistent/net"), "", Vec::new());
        assert!(net.interfaces.is_empty());
        assert!(net.error.is_some());
    }

    #[test]
    fn quality_maps_to_four_buckets() {
        assert_eq!(signal_level(0.0), 0);
        assert_eq!(signal_level(1.0), 1);
        assert_eq!(signal_level(35.0), 2);
        assert_eq!(signal_level(53.0), 4);
        assert_eq!(signal_level(200.0), 4);
    }

    #[test]
    fn links_skip_interfaces_without_a_connection() {
        let text = "enp0s3:Wired connection 1\nwlp2s0:--\nlo:lo\n";
        let found = parse_links(text);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].0, "enp0s3");
        assert_eq!(found[0].1, "Wired connection 1");
        assert_eq!(found[1].0, "lo");
    }

    #[test]
    fn links_keep_colons_inside_the_connection_name() {
        let found = parse_links("enp0s3:Office: LAN\n");
        assert_eq!(found[0].1, "Office: LAN");
    }

    #[test]
    fn gateways_come_from_the_default_route() {
        let text = "default via 10.0.2.2 dev enp0s3 proto dhcp src 10.0.2.15 metric 100
default via 10.0.2.2 dev enp0s3 metric 200
default via 192.168.1.1 dev wlp2s0 proto dhcp metric 600
";
        let found = parse_gateways(text);
        // 同一块网卡的多条默认路由只留第一条。
        assert_eq!(found.len(), 2);
        assert_eq!(found[0], ("enp0s3".to_string(), "10.0.2.2".to_string()));
        assert_eq!(found[1], ("wlp2s0".to_string(), "192.168.1.1".to_string()));
    }

    #[test]
    fn settings_read_the_current_method_and_fields() {
        let text = "ipv4.method:manual
ipv4.addresses:192.168.1.10/24,192.168.1.11/24
ipv4.gateway:192.168.1.1
ipv4.dns:8.8.8.8,1.1.1.1
";
        let found = parse_settings(text);
        assert!(!found.automatic);
        assert_eq!(found.address.as_deref(), Some("192.168.1.10/24"));
        assert_eq!(found.gateway, "192.168.1.1");
        assert_eq!(found.dns, vec!["8.8.8.8", "1.1.1.1"]);
    }

    #[test]
    fn settings_default_to_automatic_without_dns() {
        let text = "ipv4.method:auto
ipv4.addresses:
ipv4.gateway:
ipv4.dns:
";
        let found = parse_settings(text);
        assert!(found.automatic);
        assert!(found.address.is_none());
        assert!(found.gateway.is_empty());
        assert!(found.dns.is_empty());
    }

    #[test]
    fn wireless_file_parsing() {
        let text = "Inter-| sta-|   Quality        |   Discarded packets               | Missed | WE
 face | tus | link level noise |  nwid  crypt   frag  retry   misc | beacon | 22
 wlp2s0: 0000   52.  -52.  -256        0      0      0      0      0        0
";
        let levels = parse_wireless(text);
        assert_eq!(levels.len(), 1);
        assert_eq!(levels[0].0, "wlp2s0");
        assert!(levels[0].1 >= 1);
    }

    #[test]
    fn wifi_list_merges_same_ssid_and_ranks_connected_first() {
        let text = "home:48:WPA2:no
home:88:WPA2:yes
Neighbour:31:WPA2:no
Cafe:100::no
";
        let found = parse_wifi(text);
        assert_eq!(found.len(), 3);
        // 已连接的「home」合并掉两条 BSSID 后仍排第一。
        assert_eq!(found[0].ssid, "home");
        assert!(found[0].connected);
        assert_eq!(found[0].level, 4);
        assert_eq!(found[1].ssid, "Cafe");
        assert!(!found[1].secured());
        assert_eq!(found[2].ssid, "Neighbour");
    }

    #[test]
    fn wifi_list_skips_hidden_networks() {
        let text = ":72:WPA2:no\nVisible:40:WPA2:no\n";
        let found = parse_wifi(text);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].ssid, "Visible");
    }

    #[test]
    fn wifi_list_keeps_colons_inside_ssid() {
        // nmcli -t 把字段内的冒号转义成 `\:`，切错就会把 SSID 截断。
        let found = parse_wifi("Office\\:5G:64:WPA2:no\n");
        assert_eq!(found[0].ssid, "Office:5G");
        assert_eq!(found[0].level, 3);
    }

    #[test]
    fn wifi_summary_marks_connection_state() {
        let open = Wifi {
            ssid: "Cafe".into(),
            level: 4,
            security: String::new(),
            connected: false,
        };
        assert_eq!(open.summary(), "开放网络");
        assert!(!open.secured());

        let joined = Wifi {
            ssid: "home".into(),
            level: 4,
            security: "WPA2".into(),
            connected: true,
        };
        assert_eq!(joined.summary(), "已连接 · WPA2");
        assert!(joined.secured());
    }

    #[test]
    fn wifi_signal_percent_maps_to_four_buckets() {
        assert_eq!(percent_level(0.0), 0);
        assert_eq!(percent_level(1.0), 1);
        assert_eq!(percent_level(30.0), 2);
        assert_eq!(percent_level(60.0), 3);
        assert_eq!(percent_level(100.0), 4);
    }
}
