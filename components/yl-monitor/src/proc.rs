//! `/proc` 采样层：CPU、内存、负载与进程列表。
//!
//! 所有解析函数只吃文本、不读盘，因此任意平台都能用固定样本跑单测；真正
//! 读 `/proc` 只发生在 [`Monitor::refresh`]，且只在窗口存活期间按秒级触发，
//! 窗口关掉后不再有任何采样。

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

/// Linux 主流架构的内存页大小。不做运行时探测，避免多一条平台分支。
const PAGE_BYTES: u64 = 4096;

/// `/proc/stat` 里一行 `cpu*` 的时间片累加值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuTimes {
    pub user: u64,
    pub nice: u64,
    pub system: u64,
    pub idle: u64,
    pub iowait: u64,
    pub irq: u64,
    pub softirq: u64,
    pub steal: u64,
}

impl CpuTimes {
    /// 全部时间片之和。
    pub fn total(self) -> u64 {
        self.user
            .saturating_add(self.nice)
            .saturating_add(self.system)
            .saturating_add(self.idle)
            .saturating_add(self.iowait)
            .saturating_add(self.irq)
            .saturating_add(self.softirq)
            .saturating_add(self.steal)
    }

    /// 非空闲时间片。`iowait` 归入空闲：等 IO 时 CPU 确实闲着。
    pub fn busy(self) -> u64 {
        self.total()
            .saturating_sub(self.idle.saturating_add(self.iowait))
    }

    fn parse(fields: &[&str]) -> Option<Self> {
        let mut values = [0u64; 8];
        let mut seen = 0;
        for field in fields {
            let Ok(value) = field.parse::<u64>() else {
                break;
            };
            if seen == values.len() {
                break;
            }
            values[seen] = value;
            seen += 1;
        }
        if seen < 4 {
            return None;
        }
        Some(Self {
            user: values[0],
            nice: values[1],
            system: values[2],
            idle: values[3],
            iowait: values[4],
            irq: values[5],
            softirq: values[6],
            steal: values[7],
        })
    }

    /// 相对上一次采样的占用百分比，落在 `0.0..=100.0`。
    pub fn percent_since(self, prev: Self) -> f32 {
        let busy = self.busy().saturating_sub(prev.busy());
        let total = self.total().saturating_sub(prev.total());
        if total == 0 {
            return 0.0;
        }
        (busy as f32 / total as f32 * 100.0).clamp(0.0, 100.0)
    }
}

/// 整体与逐核的 CPU 时间片。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CpuStat {
    pub total: CpuTimes,
    pub cores: Vec<CpuTimes>,
}

impl CpuStat {
    /// 解析 `/proc/stat` 文本，按 `cpu0..cpuN` 顺序返回核心。
    pub fn parse(text: &str) -> Self {
        let mut total = CpuTimes::default();
        let mut cores: Vec<(usize, CpuTimes)> = Vec::new();
        for line in text.lines() {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let Some(label) = fields.first() else {
                continue;
            };
            if *label == "cpu" {
                if let Some(times) = CpuTimes::parse(&fields[1..]) {
                    total = times;
                }
            } else if let Some(index) = label.strip_prefix("cpu") {
                let Ok(index) = index.parse::<usize>() else {
                    continue;
                };
                if let Some(times) = CpuTimes::parse(&fields[1..]) {
                    cores.push((index, times));
                }
            }
        }
        cores.sort_by_key(|(index, _)| *index);
        let cores = cores.into_iter().map(|(_, times)| times).collect();
        Self { total, cores }
    }
}

/// `/proc/meminfo` 里的总内存与可用内存，单位字节。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Memory {
    pub total: u64,
    pub available: u64,
}

impl Memory {
    pub fn parse(text: &str) -> Option<Self> {
        let mut total = None;
        let mut available = None;
        for line in text.lines() {
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let Some(number) = value.split_whitespace().next() else {
                continue;
            };
            let Ok(kib) = number.parse::<u64>() else {
                continue;
            };
            match key.trim() {
                "MemTotal" => total = Some(kib.saturating_mul(1024)),
                "MemAvailable" => available = Some(kib.saturating_mul(1024)),
                _ => {}
            }
        }
        let total = total?;
        let available = available.unwrap_or(total).min(total);
        Some(Self { total, available })
    }

    pub fn used(self) -> u64 {
        self.total.saturating_sub(self.available)
    }

    pub fn used_percent(self) -> f32 {
        if self.total == 0 {
            return 0.0;
        }
        (self.used() as f32 / self.total as f32 * 100.0).clamp(0.0, 100.0)
    }
}

/// 磁盘用量与实时吞吐。用量取挂载点，吞吐取整盘计数器差值。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Disk {
    pub mount: String,
    pub total: u64,
    pub available: u64,
    /// 每秒读取字节。
    pub read_rate: u64,
    /// 每秒写入字节。
    pub write_rate: u64,
}

impl Disk {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.available)
    }

    pub fn used_percent(&self) -> f32 {
        if self.total == 0 {
            return 0.0;
        }
        (self.used() as f32 / self.total as f32 * 100.0).clamp(0.0, 100.0)
    }
}

/// `/proc/diskstats` 一行里关心的两个累计扇区数。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiskStatLine {
    pub name: String,
    pub sectors_read: u64,
    pub sectors_written: u64,
}

/// 整盘累计字节数，用于跨采样算吞吐。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiskCounters {
    pub read_bytes: u64,
    pub write_bytes: u64,
}

impl DiskCounters {
    /// 相对上一次采样、经过 `seconds` 秒后的每秒读写字节。
    pub fn rate_since(self, prev: Self, seconds: f32) -> (u64, u64) {
        let secs = seconds.max(1e-3);
        let read = self.read_bytes.saturating_sub(prev.read_bytes);
        let write = self.write_bytes.saturating_sub(prev.write_bytes);
        ((read as f32 / secs) as u64, (write as f32 / secs) as u64)
    }
}

/// 解析 `/proc/diskstats`，只做逐行切分，是否整盘由调用方再筛。
pub fn parse_diskstats(text: &str) -> Vec<DiskStatLine> {
    let mut out = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 10 {
            continue;
        }
        let Ok(sectors_read) = fields[5].parse::<u64>() else {
            continue;
        };
        let Ok(sectors_written) = fields[9].parse::<u64>() else {
            continue;
        };
        out.push(DiskStatLine {
            name: fields[2].to_string(),
            sectors_read,
            sectors_written,
        });
    }
    out
}

/// GPU 概览。虚拟或缺失驱动的机器上，利用率可能拿不到，此时保持 `None`。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gpu {
    pub name: String,
    pub usage: Option<f32>,
    pub vram_used: Option<u64>,
    pub vram_total: Option<u64>,
}

impl Gpu {
    pub fn available(&self) -> bool {
        self.usage.is_some()
    }
}

/// 一个 systemd 服务单元。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Service {
    pub name: String,
    pub load: String,
    pub active: String,
    pub sub: String,
    pub description: String,
}

/// 列表页签。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Processes,
    Services,
    Startups,
}

impl Tab {
    pub const ALL: [Tab; 3] = [Tab::Processes, Tab::Services, Tab::Startups];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Processes => "进程",
            Tab::Services => "服务",
            Tab::Startups => "启动项",
        }
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|tab| *tab == self).unwrap_or(0)
    }

    pub fn next(self) -> Self {
        match self {
            Tab::Processes => Tab::Services,
            Tab::Services => Tab::Startups,
            Tab::Startups => Tab::Processes,
        }
    }
}

/// 解析 `systemctl list-units` 的 `--no-legend --plain` 输出。
pub fn parse_services(text: &str) -> Vec<Service> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start_matches(|c: char| {
            c == '●' || c == '*' || c.is_whitespace()
        });
        let fields: Vec<&str> = trimmed.split_whitespace().collect();
        if fields.len() < 4 {
            continue;
        }
        let name = fields[0];
        if !name.contains('.') {
            continue;
        }
        out.push(Service {
            name: name.to_string(),
            load: fields[1].to_string(),
            active: fields[2].to_string(),
            sub: fields[3].to_string(),
            description: fields[4..].join(" "),
        });
    }
    out
}

/// 启动项来源目录。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StartupSource {
    #[default]
    User,
    System,
}

impl StartupSource {
    pub fn label(self) -> &'static str {
        match self {
            StartupSource::User => "用户",
            StartupSource::System => "系统",
        }
    }
}

/// 一个 XDG autostart 条目。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Startup {
    pub name: String,
    pub exec: String,
    pub enabled: bool,
    pub source: StartupSource,
    /// 条目文件的绝对路径；改状态时从它读原文。
    pub path: PathBuf,
    /// 文件名，用于在用户目录里生成同名覆盖条目。
    pub file: String,
}

impl Startup {
    pub fn state_label(&self) -> &'static str {
        if self.enabled {
            "已启用"
        } else {
            "已禁用"
        }
    }
}

/// 解析 `.desktop` 的 `[Desktop Entry]` 组：返回（名称、命令、是否启用）。
///
/// 缺 `Name` 或 `Exec` 的条目视为无效：没有命令启动不了，没有名字也没法在
/// 列表里认出来。
pub fn parse_startup(text: &str) -> Option<(String, String, bool)> {
    let mut group = String::new();
    let mut name = String::new();
    let mut exec = String::new();
    let mut hidden = false;
    let mut gnome = true;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            group = trimmed.to_string();
            continue;
        }
        if group != "[Desktop Entry]" {
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        match key {
            "Name" if name.is_empty() => name = value.to_string(),
            "Exec" if exec.is_empty() => exec = strip_field_codes(value),
            "Hidden" => hidden = is_true(value),
            "X-GNOME-Autostart-enabled" => gnome = !is_false(value),
            _ => {}
        }
    }
    if name.is_empty() || exec.is_empty() {
        return None;
    }
    Some((name, exec, !hidden && gnome))
}

fn is_true(value: &str) -> bool {
    matches!(value.to_ascii_lowercase().as_str(), "true" | "1" | "yes")
}

fn is_false(value: &str) -> bool {
    matches!(value.to_ascii_lowercase().as_str(), "false" | "0" | "no")
}

/// 去掉 `Exec` 里的 `%f` / `%U` 之类字段码，只留给人看的命令。
fn strip_field_codes(value: &str) -> String {
    value
        .split_whitespace()
        .filter(|part| !part.starts_with('%'))
        .collect::<Vec<_>>()
        .join(" ")
}

/// 重写 `.desktop` 文本，把启用状态落到 `Hidden=` 上。
///
/// `X-GNOME-Autostart-enabled` 一并清掉：两个开关互相矛盾时，读回来还得猜
/// 谁优先，不如只留一个真相源。
pub fn rewrite_startup(text: &str, enabled: bool) -> String {
    let hidden = if enabled {
        "Hidden=false"
    } else {
        "Hidden=true"
    };
    let mut out = String::with_capacity(text.len() + hidden.len() + 1);
    let mut group = String::new();
    let mut patched = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            group = trimmed.to_string();
            out.push_str(line);
            out.push('\n');
            if group == "[Desktop Entry]" {
                out.push_str(hidden);
                out.push('\n');
                patched = true;
            }
            continue;
        }
        if group == "[Desktop Entry]" {
            if let Some((key, _)) = trimmed.split_once('=') {
                let key = key.trim();
                if key == "Hidden" || key == "X-GNOME-Autostart-enabled" {
                    continue;
                }
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    if !patched {
        out.push_str("[Desktop Entry]\n");
        out.push_str(hidden);
        out.push('\n');
    }
    out
}

/// 当前桌面名：`XDG_CURRENT_DESKTOP` 优先，退回 `XDG_SESSION_DESKTOP`。
/// 两者可能用 `:` 或 `;` 分隔多个名字，统一拆成小写列表。
fn desktop_names() -> Vec<String> {
    let raw = std::env::var("XDG_CURRENT_DESKTOP")
        .or_else(|_| std::env::var("XDG_SESSION_DESKTOP"))
        .unwrap_or_default();
    split_names(&raw)
}

fn split_names(raw: &str) -> Vec<String> {
    raw.split([':', ';'])
        .map(|name| name.trim().to_lowercase())
        .filter(|name| !name.is_empty())
        .collect()
}

/// 读 `OnlyShowIn` / `NotShowIn`，只认 `[Desktop Entry]` 组。
fn startup_desktop_rules(text: &str) -> (Vec<String>, Vec<String>) {
    let mut group = String::new();
    let (mut only, mut not) = (Vec::new(), Vec::new());
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            group = trimmed.to_string();
            continue;
        }
        if group != "[Desktop Entry]" {
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        match key.trim() {
            "OnlyShowIn" => only = split_names(value),
            "NotShowIn" => not = split_names(value),
            _ => {}
        }
    }
    (only, not)
}

/// XDG 规定的适用性判断：`OnlyShowIn` 命中其一才启动，`NotShowIn` 命中则不启动。
/// 桌面名未知时一律放行 —— 宁可多显示一条，也不要凭空藏掉用户的条目。
fn desktop_allows(only: &[String], not: &[String], current: &[String]) -> bool {
    if current.is_empty() {
        return true;
    }
    if only.iter().any(|name| current.contains(name)) {
        return true;
    }
    if !only.is_empty() {
        return false;
    }
    !not.iter().any(|name| current.contains(name))
}

/// 用户与系统两处 autostart 目录，用户目录在前（同名条目由用户覆盖系统）。
fn startup_dirs() -> Vec<(PathBuf, StartupSource)> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push((
            PathBuf::from(home).join(".config/autostart"),
            StartupSource::User,
        ));
    }
    dirs.push((PathBuf::from("/etc/xdg/autostart"), StartupSource::System));
    dirs
}

/// 用户 autostart 目录。
fn user_startup_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".config/autostart"))
}

/// 读全部启动项：用户目录优先，同名文件只取第一份。
fn read_startups() -> Vec<Startup> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    let current = desktop_names();
    for (dir, source) in startup_dirs() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension().and_then(|ext| ext.to_str()) == Some("desktop")
            })
            .collect();
        files.sort();
        for path in files {
            let Some(file) = path
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_string)
            else {
                continue;
            };
            if seen.contains(&file) {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let Some((name, exec, enabled)) = parse_startup(&text) else {
                continue;
            };
            let (only, not) = startup_desktop_rules(&text);
            if !desktop_allows(&only, &not, &current) {
                continue;
            }
            seen.insert(file.clone());
            out.push(Startup {
                name,
                exec,
                enabled,
                source,
                path,
                file,
            });
        }
    }
    out.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.file.cmp(&b.file))
    });
    out
}

/// 启动项搜索匹配：名称或命令命中即可。
pub fn matches_startup(startup: &Startup, needle: &str) -> bool {
    let needle = needle.trim().to_lowercase();
    if needle.is_empty() {
        return true;
    }
    startup.name.to_lowercase().contains(&needle)
        || startup.exec.to_lowercase().contains(&needle)
}

/// 改一个启动项的启用状态。
///
/// 用户目录里的条目就地重写；系统条目不能写 `/etc`，改为在用户目录生成
/// 同名覆盖条目 —— 这正是 XDG autostart 规定的覆盖方式。
pub fn set_startup_enabled(startup: &Startup, enabled: bool) -> io::Result<()> {
    let text = fs::read_to_string(&startup.path)?;
    let rewritten = rewrite_startup(&text, enabled);
    match startup.source {
        StartupSource::User => fs::write(&startup.path, rewritten),
        StartupSource::System => {
            let dir = user_startup_dir().ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "未设置 HOME")
            })?;
            fs::create_dir_all(&dir)?;
            fs::write(dir.join(&startup.file), rewritten)
        }
    }
}

/// 单个进程的采样结果。`cpu` / `mem` 是百分比，由 [`Monitor`] 跨采样计算。
#[derive(Clone, Debug, PartialEq)]
pub struct Process {
    pub pid: i32,
    pub name: String,
    pub command: String,
    pub state: char,
    pub ticks: u64,
    /// 常驻内存（字节）。优先取 `/proc/<pid>/smaps_rollup` 的 Pss，即共享页
    /// 按比例分摊后的真实占用；读不到时退回 `/proc/<pid>/stat` 的 RSS。
    pub rss: u64,
    pub threads: u32,
    pub cpu: f32,
    pub mem: f32,
}

impl Process {
    pub fn state_label(&self) -> &'static str {
        state_label(self.state)
    }
}

/// 进程状态字母的中文含义。
pub fn state_label(state: char) -> &'static str {
    match state {
        'R' => "运行",
        'S' => "睡眠",
        'D' => "等待",
        'Z' => "僵尸",
        'T' => "停止",
        'I' => "空闲",
        'X' | 'x' => "已结束",
        _ => "未知",
    }
}

/// 解析 `/proc/<pid>/stat`。`comm` 可能含空格与括号，所以取第一处 `(` 与
/// 最后一处 `)` 之间的内容，其余字段按位置索引。
pub fn parse_stat(text: &str) -> Option<Process> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    if close <= open {
        return None;
    }
    let pid = text[..open].trim().parse::<i32>().ok()?;
    let name = text[open + 1..close].to_string();
    let fields: Vec<&str> = text[close + 1..].split_whitespace().collect();
    if fields.len() < 22 {
        return None;
    }
    let state = fields[0].chars().next()?;
    let ticks = fields[11]
        .parse::<u64>()
        .ok()?
        .saturating_add(fields[12].parse::<u64>().ok()?);
    let threads = fields[17].parse::<u32>().unwrap_or(1);
    let rss = fields[21].parse::<u64>().ok()?.saturating_mul(PAGE_BYTES);
    Some(Process {
        pid,
        name,
        command: String::new(),
        state,
        ticks,
        rss,
        threads,
        cpu: 0.0,
        mem: 0.0,
    })
}

/// 读 `/proc/<pid>/smaps_rollup` 的 `Pss` 行（单位转成字节）。
///
/// `stat` 里的 RSS 把共享页整份记在每个进程头上：十个组件共用同一份 8 MB
/// 中文字体时会被重复计成 80 MB。Pss 按「映射该页的进程数」分摊，才反映这个
/// 进程真实占了多少物理内存。内核不支持或权限不足时返回 `None`，退回 RSS。
fn read_pss(dir: &Path) -> Option<u64> {
    fs::read_to_string(dir.join("smaps_rollup"))
        .ok()
        .and_then(|text| parse_pss(&text))
}

/// 从 `smaps_rollup` 文本里取 `Pss:` 行，换算成字节。
pub fn parse_pss(text: &str) -> Option<u64> {
    text.lines()
        .find_map(|line| line.strip_prefix("Pss:"))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|kb| kb.parse::<u64>().ok())
        .map(|kb| kb.saturating_mul(1024))
}

/// 解析 `/proc/<pid>/cmdline`：NUL 分隔的 argv，拼成一行。
pub fn parse_cmdline(raw: &[u8]) -> String {
    let mut parts: Vec<String> = Vec::new();
    for part in raw.split(|byte| *byte == 0) {
        let text = String::from_utf8_lossy(part);
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            parts.push(trimmed.to_string());
        }
    }
    parts.join(" ")
}

/// 列表排序键。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortKey {
    #[default]
    Cpu,
    Memory,
    Name,
    Pid,
}

impl SortKey {
    pub const ALL: [SortKey; 4] =
        [SortKey::Cpu, SortKey::Memory, SortKey::Name, SortKey::Pid];

    pub fn label(self) -> &'static str {
        match self {
            SortKey::Cpu => "CPU",
            SortKey::Memory => "内存",
            SortKey::Name => "名称",
            SortKey::Pid => "PID",
        }
    }

    pub fn next(self) -> Self {
        match self {
            SortKey::Cpu => SortKey::Memory,
            SortKey::Memory => SortKey::Name,
            SortKey::Name => SortKey::Pid,
            SortKey::Pid => SortKey::Cpu,
        }
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|key| *key == self).unwrap_or(0)
    }
}

/// 按排序键比较两个进程：数值键降序，文本键升序，PID 兜底保证稳定。
pub fn compare(a: &Process, b: &Process, key: SortKey) -> Ordering {
    let primary = match key {
        SortKey::Cpu => b.cpu.total_cmp(&a.cpu),
        SortKey::Memory => b.rss.cmp(&a.rss),
        SortKey::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        SortKey::Pid => a.pid.cmp(&b.pid),
    };
    primary.then_with(|| a.pid.cmp(&b.pid))
}

/// 按排序键就地排序：数值键降序，文本键升序，PID 兜底保证稳定。
pub fn sort_processes(list: &mut [Process], key: SortKey) {
    list.sort_by(|a, b| compare(a, b, key));
}

/// 搜索命中档位：数字越小，越贴近「用户想找的那一行」。
///
/// 名称前缀命中排最前，其次名称包含、PID 包含、命令行包含。过滤后先按
/// 档位、再按用户选的排序键排，所以输入 `y` 时名称带 y 的进程排在最上面，
/// 命令行里恰好含 y 的进程只会沉到后面，不会挤到前面冒充命中。
pub fn match_rank(process: &Process, needle: &str) -> Option<u8> {
    let needle = needle.trim().to_lowercase();
    if needle.is_empty() {
        return Some(0);
    }
    let name = process.name.to_lowercase();
    if name.starts_with(&needle) {
        return Some(0);
    }
    if name.contains(&needle) {
        return Some(1);
    }
    if process.pid.to_string().contains(&needle) {
        return Some(2);
    }
    if process.command.to_lowercase().contains(&needle) {
        return Some(3);
    }
    None
}

/// 搜索匹配：名称、命令行、PID 任一命中即可。
pub fn matches(process: &Process, needle: &str) -> bool {
    match_rank(process, needle).is_some()
}

/// 服务搜索匹配：单元名或描述命中即可。
pub fn matches_service(service: &Service, needle: &str) -> bool {
    let needle = needle.trim().to_lowercase();
    if needle.is_empty() {
        return true;
    }
    service.name.to_lowercase().contains(&needle)
        || service.description.to_lowercase().contains(&needle)
}

/// 吞吐速率文本：在字节数后面补一个每秒。
pub fn rate_text(bytes: u64) -> String {
    format!("{}/s", yl_core::units::human_bytes(bytes))
}

/// 百分比文本，保留一位小数。
pub fn percent_text(value: f32) -> String {
    format!("{:.1}%", value.clamp(0.0, 100.0))
}

/// 一次完整采样。
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub cpu: f32,
    pub cores: Vec<f32>,
    pub memory: Memory,
    pub load: f32,
    pub processes: Vec<Process>,
    pub disk: Disk,
    pub gpu: Gpu,
    pub services: Vec<Service>,
    pub startups: Vec<Startup>,
}

impl Snapshot {
    pub fn process_count(&self) -> usize {
        self.processes.len()
    }

    pub fn thread_count(&self) -> u32 {
        self.processes.iter().map(|process| process.threads).sum()
    }
}

/// 上一次采样的原始值，用于算增量。
#[derive(Default)]
struct Prev {
    total: CpuTimes,
    cores: Vec<CpuTimes>,
    ticks: HashMap<i32, u64>,
}

/// 采样器。保留上一次的 CPU 时间片与进程时间片，其余全是派生值。
#[derive(Default)]
pub struct Monitor {
    prev: Option<Prev>,
    prev_disk: Option<(DiskCounters, Instant)>,
    pub snapshot: Snapshot,
    pub error: Option<String>,
}

impl Monitor {
    pub fn new() -> Self {
        Self::default()
    }

    /// 读一次 `/proc` 并更新快照。读失败时保留旧快照，只记一条错误。
    pub fn refresh(&mut self) {
        let stat = match fs::read_to_string("/proc/stat") {
            Ok(text) => text,
            Err(err) => {
                self.error = Some(format!("读取 /proc/stat 失败：{err}"));
                return;
            }
        };
        let meminfo = fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let loadavg = fs::read_to_string("/proc/loadavg").unwrap_or_default();
        let processes = read_processes();
        self.error = None;
        self.apply(&stat, &meminfo, &loadavg, processes);
        self.refresh_disk();
        self.refresh_gpu();
    }

    /// 纯计算入口：给定三份文本与进程列表，产出快照。
    pub fn apply(
        &mut self,
        stat: &str,
        meminfo: &str,
        loadavg: &str,
        mut processes: Vec<Process>,
    ) {
        let cpu = CpuStat::parse(stat);
        let memory = Memory::parse(meminfo).unwrap_or_default();
        let load = loadavg
            .split_whitespace()
            .next()
            .and_then(|value| value.parse::<f32>().ok())
            .unwrap_or(0.0);

        let cores = cpu.cores.len().max(1) as f32;
        let prev = self.prev.take();

        let total_percent = match &prev {
            Some(prev) => cpu.total.percent_since(prev.total),
            None => 0.0,
        };
        let core_percent: Vec<f32> = cpu
            .cores
            .iter()
            .enumerate()
            .map(|(index, times)| match &prev {
                Some(prev) => match prev.cores.get(index) {
                    Some(prev) => times.percent_since(*prev),
                    None => 0.0,
                },
                None => 0.0,
            })
            .collect();

        let mut ticks: HashMap<i32, u64> =
            HashMap::with_capacity(processes.len());
        for process in &mut processes {
            ticks.insert(process.pid, process.ticks);
            let previous = prev
                .as_ref()
                .and_then(|prev| prev.ticks.get(&process.pid).copied());
            process.cpu = match (previous, &prev) {
                (Some(previous), Some(prev)) => {
                    let delta = process.ticks.saturating_sub(previous);
                    let total =
                        cpu.total.total().saturating_sub(prev.total.total());
                    if total == 0 {
                        0.0
                    } else {
                        (delta as f32 / total as f32 * cores * 100.0)
                            .clamp(0.0, 100.0)
                    }
                }
                _ => 0.0,
            };
            process.mem = if memory.total == 0 {
                0.0
            } else {
                (process.rss as f32 / memory.total as f32 * 100.0)
                    .clamp(0.0, 100.0)
            };
        }

        self.snapshot.cpu = total_percent;
        self.snapshot.cores = core_percent;
        self.snapshot.memory = memory;
        self.snapshot.load = load;
        self.snapshot.processes = processes;
        self.prev = Some(Prev {
            total: cpu.total,
            cores: cpu.cores,
            ticks,
        });
    }

    fn refresh_disk(&mut self) {
        let mut disk = Disk::default();
        if let Some((mount, total, available)) = read_disk_usage("/") {
            disk.mount = mount;
            disk.total = total;
            disk.available = available;
        }
        if let Some(counters) = read_disk_counters() {
            let now = Instant::now();
            if let Some((prev, at)) = self.prev_disk {
                let seconds = now.saturating_duration_since(at).as_secs_f32();
                let (read, write) = counters.rate_since(prev, seconds);
                disk.read_rate = read;
                disk.write_rate = write;
            }
            self.prev_disk = Some((counters, now));
        }
        self.snapshot.disk = disk;
    }

    fn refresh_gpu(&mut self) {
        self.snapshot.gpu = read_gpu().unwrap_or_default();
    }

    /// 单独刷新 systemd 服务列表。开销高于 `/proc`，由调用方按需触发。
    pub fn refresh_services(&mut self) {
        self.snapshot.services = read_services();
    }

    /// 单独刷新启动项列表。只读几个 `.desktop` 文件，同样按需触发。
    pub fn refresh_startups(&mut self) {
        self.snapshot.startups = read_startups();
    }
}

fn read_disk_usage(mount: &str) -> Option<(String, u64, u64)> {
    let path = std::ffi::CString::new(mount).ok()?;
    let mut buf: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(path.as_ptr(), &mut buf) };
    if rc != 0 {
        return None;
    }
    let block = if buf.f_frsize > 0 {
        buf.f_frsize as u64
    } else {
        buf.f_bsize as u64
    };
    let total = (buf.f_blocks as u64).saturating_mul(block);
    let available = (buf.f_bavail as u64).saturating_mul(block);
    Some((mount.to_string(), total, available))
}

fn read_disk_counters() -> Option<DiskCounters> {
    let text = fs::read_to_string("/proc/diskstats").ok()?;
    let mut sum = DiskCounters::default();
    for line in parse_diskstats(&text) {
        if !is_whole_disk(&line.name) {
            continue;
        }
        sum.read_bytes = sum
            .read_bytes
            .saturating_add(line.sectors_read.saturating_mul(512));
        sum.write_bytes = sum
            .write_bytes
            .saturating_add(line.sectors_written.saturating_mul(512));
    }
    Some(sum)
}

/// 只统计整盘：分区与 `dm-*` 映射会与底层整盘重复计数，`loop`/`ram` 是内存盘。
fn is_whole_disk(name: &str) -> bool {
    if name.starts_with("loop")
        || name.starts_with("ram")
        || name.starts_with("dm-")
    {
        return false;
    }
    Path::new(&format!("/sys/block/{name}")).exists()
}

fn read_gpu() -> Option<Gpu> {
    let entries = fs::read_dir("/sys/class/drm").ok()?;
    for entry in entries.flatten() {
        let file = entry.file_name();
        let Some(name) = file.to_str() else {
            continue;
        };
        let Some(index) = name.strip_prefix("card") else {
            continue;
        };
        if index.is_empty() || !index.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let device = entry.path().join("device");
        if !device.is_dir() {
            continue;
        }
        return Some(gpu_from_device(&device));
    }
    None
}

fn gpu_from_device(device: &Path) -> Gpu {
    Gpu {
        name: fs::read_to_string(device.join("uevent"))
            .ok()
            .and_then(|text| {
                text.lines().find_map(|line| {
                    line.strip_prefix("DRIVER=").map(str::to_string)
                })
            })
            .filter(|driver| !driver.is_empty())
            .unwrap_or_else(|| "GPU".to_string()),
        usage: fs::read_to_string(device.join("gpu_busy_percent"))
            .ok()
            .and_then(|text| text.trim().parse::<f32>().ok())
            .map(|value| value.clamp(0.0, 100.0)),
        vram_total: fs::read_to_string(device.join("mem_info_vram_total"))
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok()),
        vram_used: fs::read_to_string(device.join("mem_info_vram_used"))
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok()),
    }
}

fn read_services() -> Vec<Service> {
    let output = Command::new("systemctl")
        .args([
            "list-units",
            "--type=service",
            "--all",
            "--no-legend",
            "--no-pager",
            "--plain",
            "--quiet",
        ])
        .output();
    match output {
        Ok(out) if out.status.success() => {
            parse_services(&String::from_utf8_lossy(&out.stdout))
        }
        _ => Vec::new(),
    }
}

fn read_processes() -> Vec<Process> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut list = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Ok(pid) = name.parse::<i32>() else {
            continue;
        };
        if pid <= 0 {
            continue;
        }
        let Ok(stat) = fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let Some(mut process) = parse_stat(&stat) else {
            continue;
        };
        // 共享页按比例分摊，避免字体、动态库被每个进程重复计数。
        if let Some(pss) = read_pss(&entry.path()) {
            process.rss = pss;
        }
        let cmdline = fs::read(entry.path().join("cmdline"))
            .map(|raw| parse_cmdline(&raw))
            .unwrap_or_default();
        process.command = if cmdline.is_empty() {
            format!("[{}]", process.name)
        } else {
            cmdline
        };
        list.push(process);
    }
    list
}

/// 结束进程。`force` 为真时发 `SIGKILL`，否则先发 `SIGTERM` 让它自行收尾。
/// PID 1 与本进程自身一律拒绝，避免把会话或桌面一起带走。
pub fn terminate(pid: i32, force: bool) -> io::Result<()> {
    let self_pid = unsafe { libc::getpid() };
    if pid <= 1 || pid == self_pid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "拒绝结束系统进程或自身",
        ));
    }
    let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
    let result = unsafe { libc::kill(pid, signal) };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT: &str = "\
cpu  100 0 100 800 0 0 0 0 0 0
cpu0 50 0 50 400 0 0 0 0 0 0
cpu1 50 0 50 400 0 0 0 0 0 0
intr 12345
";

    const STAT_NEXT: &str = "\
cpu  150 0 100 850 0 0 0 0 0 0
cpu0 75 0 50 425 0 0 0 0 0 0
cpu1 75 0 50 425 0 0 0 0 0 0
";

    fn sample(name: &str, state: char) -> Process {
        Process {
            pid: 10,
            name: name.to_string(),
            command: format!("/usr/bin/{name}"),
            state,
            ticks: 0,
            rss: 0,
            threads: 1,
            cpu: 0.0,
            mem: 0.0,
        }
    }

    #[test]
    fn cpu_stat_parses_total_and_cores() {
        let stat = CpuStat::parse(STAT);
        assert_eq!(stat.total.user, 100);
        assert_eq!(stat.total.idle, 800);
        assert_eq!(stat.cores.len(), 2);
        assert_eq!(stat.cores[0].system, 50);
        assert_eq!(stat.cores[1].user, 50);
    }

    #[test]
    fn cpu_percent_uses_delta() {
        let prev = CpuStat::parse(STAT).total;
        let next = CpuStat::parse(STAT_NEXT).total;
        assert!((next.percent_since(prev) - 50.0).abs() < 1e-4);
        assert_eq!(next.percent_since(next), 0.0);
    }

    #[test]
    fn cpu_percent_ignores_iowait_as_busy() {
        let prev = CpuTimes {
            idle: 100,
            iowait: 100,
            ..CpuTimes::default()
        };
        let next = CpuTimes {
            idle: 100,
            iowait: 200,
            ..CpuTimes::default()
        };
        assert_eq!(next.percent_since(prev), 0.0);
    }

    #[test]
    fn memory_parses_kib_to_bytes() {
        let text = "MemTotal:       16000000 kB\nMemFree:  1000 kB\nMemAvailable:    8000000 kB\n";
        let memory = Memory::parse(text).expect("meminfo");
        assert_eq!(memory.total, 16_000_000 * 1024);
        assert_eq!(memory.available, 8_000_000 * 1024);
        assert_eq!(memory.used(), 8_000_000 * 1024);
        assert!((memory.used_percent() - 50.0).abs() < 1e-4);
    }

    #[test]
    fn memory_missing_available_falls_back_to_total() {
        let memory = Memory::parse("MemTotal: 1000 kB\n").expect("meminfo");
        assert_eq!(memory.available, memory.total);
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn stat_parses_comm_with_spaces_and_parens() {
        let fields: Vec<String> = (0..22)
            .map(|index| match index {
                0 => "S".to_string(),
                11 => "100".to_string(),
                12 => "200".to_string(),
                17 => "3".to_string(),
                21 => "4096".to_string(),
                _ => "0".to_string(),
            })
            .collect();
        let line = format!("1234 (foo (bar) baz) {}", fields.join(" "));
        let process = parse_stat(&line).expect("stat");
        assert_eq!(process.pid, 1234);
        assert_eq!(process.name, "foo (bar) baz");
        assert_eq!(process.state, 'S');
        assert_eq!(process.ticks, 300);
        assert_eq!(process.threads, 3);
        assert_eq!(process.rss, 4096 * PAGE_BYTES);
    }

    #[test]
    fn stat_rejects_truncated_line() {
        assert!(parse_stat("42 (short) R 1 2").is_none());
        assert!(parse_stat("no parens here").is_none());
    }

    #[test]
    fn cmdline_joins_nul_separated_args() {
        assert_eq!(parse_cmdline(b"vim\0/etc/passwd\0"), "vim /etc/passwd");
        assert_eq!(parse_cmdline(b"\0\0"), "");
        assert_eq!(parse_cmdline(b"a b\0"), "a b");
    }

    #[test]
    fn pss_is_parsed_from_rollup() {
        let text = "Rss:  33488 kB\nPss:  22616 kB\nPss_Anon:  19760 kB\n";
        assert_eq!(parse_pss(text), Some(22616 * 1024));
        // 只有 RSS 的文本（旧内核没有 smaps_rollup）不能误当成 Pss。
        assert_eq!(parse_pss("Rss:  33488 kB\n"), None);
    }

    #[test]
    fn sort_orders_by_key() {
        let mut list = vec![
            Process {
                pid: 3,
                cpu: 5.0,
                rss: 900,
                ..sample("b", 'S')
            },
            Process {
                pid: 1,
                cpu: 40.0,
                rss: 100,
                ..sample("c", 'R')
            },
            Process {
                pid: 2,
                cpu: 10.0,
                rss: 400,
                ..sample("a", 'S')
            },
        ];
        sort_processes(&mut list, SortKey::Cpu);
        assert_eq!(
            list.iter().map(|p| p.pid).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        sort_processes(&mut list, SortKey::Memory);
        assert_eq!(
            list.iter().map(|p| p.pid).collect::<Vec<_>>(),
            vec![3, 2, 1]
        );
        sort_processes(&mut list, SortKey::Name);
        assert_eq!(
            list.iter().map(|p| p.pid).collect::<Vec<_>>(),
            vec![2, 3, 1]
        );
        sort_processes(&mut list, SortKey::Pid);
        assert_eq!(
            list.iter().map(|p| p.pid).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
    }

    #[test]
    fn sort_key_cycles_through_all_variants() {
        let mut key = SortKey::Cpu;
        let mut seen = Vec::new();
        for _ in 0..SortKey::ALL.len() {
            seen.push(key);
            key = key.next();
        }
        assert_eq!(key, SortKey::Cpu);
        assert_eq!(seen, SortKey::ALL.to_vec());
        assert_eq!(SortKey::ALL[SortKey::Memory.index()], SortKey::Memory);
    }

    #[test]
    fn matches_searches_name_command_and_pid() {
        let process = sample("firefox", 'S');
        assert!(matches(&process, ""));
        assert!(matches(&process, "FIRE"));
        assert!(matches(&process, "/usr/bin"));
        assert!(matches(&process, "10"));
        assert!(!matches(&process, "chrome"));
    }

    #[test]
    fn match_rank_puts_name_hits_before_command_hits() {
        // 名称前缀命中 > 名称包含 > PID 包含 > 命令行包含，
        // 命令里恰好含搜索词的进程不会排到名字命中的进程前面。
        assert_eq!(match_rank(&sample("yazi", 'S'), "y"), Some(0));
        assert_eq!(match_rank(&sample("systemd", 'S'), "y"), Some(1));
        assert_eq!(match_rank(&sample("abrt", 'S'), "10"), Some(2));
        assert_eq!(match_rank(&sample("abrt", 'S'), "usr"), Some(3));
        assert_eq!(match_rank(&sample("abrt", 'S'), "y"), None);
    }

    #[test]
    fn monitor_first_sample_reports_zero_cpu() {
        let mut monitor = Monitor::new();
        let mut processes = vec![sample("a", 'R'), sample("b", 'S')];
        processes[0].pid = 7;
        processes[0].ticks = 100;
        processes[1].pid = 8;
        processes[1].ticks = 200;
        processes[0].rss = 1024;
        monitor.apply(
            STAT,
            "MemTotal: 1000 kB\nMemAvailable: 500 kB\n",
            "0.42 0.30 0.20 1/100 42",
            processes,
        );
        assert_eq!(monitor.snapshot.cpu, 0.0);
        assert_eq!(monitor.snapshot.cores.len(), 2);
        assert!((monitor.snapshot.load - 0.42).abs() < 1e-4);
        assert_eq!(monitor.snapshot.process_count(), 2);
        assert!(monitor.snapshot.processes.iter().all(|p| p.cpu == 0.0));
        assert!(monitor.snapshot.processes[0].mem > 0.0);
    }

    #[test]
    fn monitor_second_sample_computes_cpu_delta() {
        let mut monitor = Monitor::new();
        let mut first = vec![sample("a", 'R')];
        first[0].pid = 7;
        first[0].ticks = 100;
        monitor.apply(STAT, "", "", first);
        let mut second = vec![sample("a", 'R')];
        second[0].pid = 7;
        second[0].ticks = 125;
        monitor.apply(STAT_NEXT, "", "", second);
        assert!((monitor.snapshot.cpu - 50.0).abs() < 1e-4);
        assert!((monitor.snapshot.processes[0].cpu - 50.0).abs() < 1e-4);
    }

    #[test]
    fn monitor_drops_vanished_processes() {
        let mut monitor = Monitor::new();
        monitor.apply(STAT, "", "", vec![sample("a", 'R')]);
        monitor.apply(STAT_NEXT, "", "", vec![sample("b", 'S')]);
        assert_eq!(monitor.snapshot.processes[0].name, "b");
        assert_eq!(monitor.snapshot.processes[0].cpu, 0.0);
    }

    #[test]
    fn diskstats_parses_sectors() {
        let text = "\
   8       0 sda 100 0 2048 0 50 0 4096 0 0 0 0
   8      16 sda1 100 0 2048 0 50 0 4096 0 0 0 0
   7       0 loop0 1 0 8 0 0 0 0 0 0 0 0
";
        let lines = parse_diskstats(text);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].name, "sda");
        assert_eq!(lines[0].sectors_read, 2048);
        assert_eq!(lines[0].sectors_written, 4096);
        assert_eq!(lines[2].name, "loop0");
    }

    #[test]
    fn disk_counters_rate_uses_elapsed_time() {
        let prev = DiskCounters {
            read_bytes: 0,
            write_bytes: 100,
        };
        let cur = DiskCounters {
            read_bytes: 2048,
            write_bytes: 512,
        };
        let (read, write) = cur.rate_since(prev, 2.0);
        assert_eq!(read, 1024);
        assert_eq!(write, 206);
        let zero = cur.rate_since(prev, 0.0).0;
        assert!((zero as f32 - 2048000.0).abs() <= 8.0, "got {zero}");
    }

    #[test]
    fn disk_percent_handles_empty_fs() {
        let disk = Disk {
            total: 0,
            ..Disk::default()
        };
        assert_eq!(disk.used_percent(), 0.0);
        let disk = Disk {
            total: 1000,
            available: 250,
            ..Disk::default()
        };
        assert_eq!(disk.used(), 750);
        assert!((disk.used_percent() - 75.0).abs() < 1e-4);
    }

    #[test]
    fn services_parse_systemctl_output() {
        let text = "\
  sshd.service    loaded active running OpenSSH server daemon
  cron.service    loaded failed failed  Regular background program
  dbus.service    loaded active exited  D-Bus System Message Bus
0 loaded units listed.
";
        let services = parse_services(text);
        assert_eq!(services.len(), 3);
        assert_eq!(services[0].name, "sshd.service");
        assert_eq!(services[0].active, "active");
        assert_eq!(services[0].sub, "running");
        assert_eq!(services[0].description, "OpenSSH server daemon");
        assert_eq!(services[1].active, "failed");
    }

    #[test]
    fn gpu_reports_availability() {
        assert!(!Gpu::default().available());
        let gpu = Gpu {
            usage: Some(42.0),
            ..Gpu::default()
        };
        assert!(gpu.available());
    }

    #[test]
    fn tab_cycles_and_indexes() {
        let mut tab = Tab::Processes;
        let mut seen = Vec::new();
        for _ in 0..Tab::ALL.len() {
            seen.push(tab);
            tab = tab.next();
        }
        assert_eq!(tab, Tab::Processes);
        assert_eq!(seen, Tab::ALL.to_vec());
        assert_eq!(Tab::ALL[Tab::Services.index()], Tab::Services);
        assert_eq!(Tab::ALL[Tab::Startups.index()], Tab::Startups);
    }

    #[test]
    fn startup_parses_name_exec_and_state() {
        let text = "\
[Desktop Entry]
Type=Application
Name=输入法
Exec=ibus-daemon -drx %f
Hidden=false
";
        let (name, exec, enabled) = parse_startup(text).expect("有效条目");
        assert_eq!(name, "输入法");
        assert_eq!(exec, "ibus-daemon -drx");
        assert!(enabled);
    }

    #[test]
    fn startup_hidden_and_gnome_flags_disable() {
        let text = "\
[Desktop Entry]
Name=同步工具
Exec=sync-tool
Hidden=true
";
        let (_, _, enabled) = parse_startup(text).expect("有效条目");
        assert!(!enabled);

        let text = "\
[Desktop Entry]
Name=同步工具
Exec=sync-tool
X-GNOME-Autostart-enabled=false
";
        let (_, _, enabled) = parse_startup(text).expect("有效条目");
        assert!(!enabled);
    }

    #[test]
    fn startup_requires_name_and_exec() {
        assert!(parse_startup("[Desktop Entry]\nName=只有名字\n").is_none());
        assert!(parse_startup("[Desktop Entry]\nExec=only-cmd\n").is_none());
        assert!(parse_startup("").is_none());
    }

    #[test]
    fn startup_ignores_keys_outside_desktop_entry() {
        let text = "\
[Desktop Entry]
Name=真实名称
Exec=real-cmd

[Desktop Action Extra]
Name=动作名称
Exec=action-cmd
";
        let (name, exec, _) = parse_startup(text).expect("有效条目");
        assert_eq!(name, "真实名称");
        assert_eq!(exec, "real-cmd");
    }

    #[test]
    fn rewrite_startup_toggles_hidden_and_drops_gnome_flag() {
        let text = "\
[Desktop Entry]
Type=Application
Name=同步工具
Exec=sync-tool
X-GNOME-Autostart-enabled=false
";
        let disabled = rewrite_startup(text, false);
        assert!(disabled.contains("Hidden=true"));
        assert!(!disabled.contains("X-GNOME-Autostart-enabled"));
        let (_, _, enabled) = parse_startup(&disabled).expect("有效条目");
        assert!(!enabled);

        let enabled_text = rewrite_startup(&disabled, true);
        assert!(enabled_text.contains("Hidden=false"));
        let (_, _, enabled) = parse_startup(&enabled_text).expect("有效条目");
        assert!(enabled);
    }

    #[test]
    fn rewrite_startup_keeps_other_groups() {
        let text = "\
[Desktop Entry]
Name=工具
Exec=tool

[Desktop Action New]
Name=新建
Exec=tool new
";
        let out = rewrite_startup(text, false);
        assert!(out.contains("[Desktop Action New]"));
        assert!(out.contains("Exec=tool new"));
        assert_eq!(out.matches("Hidden=").count(), 1);
    }

    #[test]
    fn set_startup_enabled_round_trips_through_disk() {
        let dir = std::env::temp_dir().join("yl-monitor-startup-test");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("demo.desktop");
        let text = "\
[Desktop Entry]
Name=演示
Exec=demo-cmd
";
        fs::write(&path, text).expect("写入临时条目");
        let startup = Startup {
            name: "演示".to_string(),
            exec: "demo-cmd".to_string(),
            enabled: true,
            source: StartupSource::User,
            path: path.clone(),
            file: "demo.desktop".to_string(),
        };

        set_startup_enabled(&startup, false).expect("禁用");
        let after = fs::read_to_string(&path).expect("回读");
        let (_, _, enabled) = parse_startup(&after).expect("有效条目");
        assert!(!enabled);

        set_startup_enabled(&startup, true).expect("恢复");
        let after = fs::read_to_string(&path).expect("回读");
        let (_, _, enabled) = parse_startup(&after).expect("有效条目");
        assert!(enabled);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_startups_yields_usable_entries() {
        let startups = read_startups();
        for startup in &startups {
            assert!(!startup.name.is_empty(), "空名称：{:?}", startup.path);
            assert!(!startup.exec.is_empty(), "空命令：{:?}", startup.path);
            assert_eq!(
                startup.path.extension().and_then(|ext| ext.to_str()),
                Some("desktop")
            );
        }
    }

    #[test]
    fn startup_desktop_rules_respect_only_and_not() {
        let current = vec!["niri".to_string()];
        assert!(desktop_allows(&[], &[], &current));
        assert!(desktop_allows(&["niri".to_string()], &[], &current));
        assert!(!desktop_allows(
            &["gnome".to_string(), "unity".to_string()],
            &[],
            &current
        ));
        assert!(!desktop_allows(&[], &["niri".to_string()], &current));
        assert!(desktop_allows(&[], &["gnome".to_string()], &current));
        // 桌面名未知时不筛选。
        assert!(desktop_allows(&["gnome".to_string()], &[], &[]));
    }

    #[test]
    fn startup_desktop_rules_read_only_desktop_entry_group() {
        let text = "\
[Desktop Entry]
OnlyShowIn=GNOME;Unity;
NotShowIn=KDE;
";
        let (only, not) = startup_desktop_rules(text);
        assert_eq!(only, vec!["gnome".to_string(), "unity".to_string()]);
        assert_eq!(not, vec!["kde".to_string()]);

        let text = "\
[Desktop Entry]
Name=工具
Exec=tool

[Desktop Action Extra]
OnlyShowIn=GNOME;
";
        let (only, _) = startup_desktop_rules(text);
        assert!(only.is_empty());
    }

    #[test]
    fn split_names_handles_colon_and_semicolon() {
        assert_eq!(
            split_names("niri:GNOME;Unity"),
            vec!["niri".to_string(), "gnome".to_string(), "unity".to_string()]
        );
        assert!(split_names("").is_empty());
    }

    #[test]
    fn startup_matches_name_or_command() {
        let startup = Startup {
            name: "输入法".to_string(),
            exec: "ibus-daemon".to_string(),
            ..Startup::default()
        };
        assert!(matches_startup(&startup, ""));
        assert!(matches_startup(&startup, "输入"));
        assert!(matches_startup(&startup, "IBUS"));
        assert!(!matches_startup(&startup, "fcitx"));
    }
}
