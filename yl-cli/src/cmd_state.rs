//! 壁纸、夜间色温、守护通信与面板唤起。

use anyhow::Context;
use yl_core::paths;
use yl_core::power::PowerState;
use yl_ipc::{
    transport, Component, ComponentRequest, Request, Response, Status,
};

use crate::support;

/// 设置壁纸：先把路径写回 `config.toml`，再通知守护。
pub fn wall_set(raw: &str) -> anyhow::Result<()> {
    let expanded = paths::expand_tilde(raw);
    if !expanded.is_file() {
        anyhow::bail!("壁纸文件不存在：{}", expanded.display());
    }

    let config_path = paths::config_file();
    let text = std::fs::read_to_string(&config_path)
        .with_context(|| format!("读取 {} 失败", config_path.display()))?;
    let patched = patch_wallpaper_path(&text, raw);
    paths::atomic_write(&config_path, &patched)?;

    match transport::send_request(&Request::SetWallpaper {
        path: raw.to_string(),
    }) {
        Ok(_) => println!("壁纸已切换为 {raw}"),
        Err(_) => println!("已写入配置，但 yld 未运行，重启守护后生效"),
    }
    Ok(())
}

/// 切换到壁纸目录中的下一张。
pub fn wall_next() -> anyhow::Result<()> {
    let response = transport::send_request(&Request::NextWallpaper)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    match response {
        Response::Ok { message } => println!("{message}"),
        Response::Error { message } => anyhow::bail!("{message}"),
        _ => println!("壁纸已切换"),
    }
    Ok(())
}

/// 让守护重新铺一次当前壁纸。
///
/// 与快捷面板「重新应用」磁贴走同一个请求：画面本身不会变，作用是把
/// 缓存里的图像重新提交一遍，修复输出重连、分辨率变化后的空白。
pub fn wall_reapply() -> anyhow::Result<()> {
    let response = transport::send_request(&Request::ReapplyWallpaper)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    match response {
        Response::Ok { message } => println!("{message}"),
        Response::Error { message } => anyhow::bail!("{message}"),
        _ => println!("壁纸已重新应用"),
    }
    Ok(())
}

/// 列出壁纸目录中受支持的图片。
///
/// 扩展名过滤统一走 `yl_core::wallpaper`，避免 CLI 与轮播逻辑各维护一份
/// 白名单——两处不一致会出现「列表里有、轮播选不到」的诡异现象。
pub fn wall_list() -> anyhow::Result<()> {
    let config = support::load_config()?;
    let dir = paths::expand_tilde(&config.wallpaper.dir);
    if !dir.is_dir() {
        // 目录不存在不是错误：`yl wall next` 此时会自动改用内置风格，
        // 列表命令只需把这件事说清楚，不必以非零状态码退出。
        println!(
            "壁纸目录不存在：{}（`yl wall next` 会自动改用内置风格）",
            dir.display()
        );
        return Ok(());
    }

    let images = yl_core::wallpaper::list_images(&dir);
    if images.is_empty() {
        println!("{} 中没有可用图片", dir.display());
    } else {
        for image in images {
            println!("{}", image.display());
        }
    }
    Ok(())
}

/// 开关壁纸自动轮播。
pub fn wall_rotate(enabled: bool) -> anyhow::Result<()> {
    apply_config_patch(|text| {
        yl_core::toml_patch::set_bool(text, "wallpaper", "auto_rotate", enabled)
    })
}

/// 设置轮播间隔（分钟）。
///
/// 上限 1440 分钟（一天）与配置层钳位保持一致：再长的间隔在桌面场景里
/// 已经没有意义，而写回一个会被钳掉的值会让用户困惑。
pub fn wall_interval(minutes: u32) -> anyhow::Result<()> {
    if !(1..=1440).contains(&minutes) {
        anyhow::bail!("轮播间隔需在 1–1440 分钟之间");
    }
    apply_config_patch(|text| {
        yl_core::toml_patch::set_int(
            text,
            "wallpaper",
            "rotate_minutes",
            minutes as i64,
        )
    })
}

/// 设置轮播顺序：`name` 按文件名循环，`random` 随机且不连续重复。
pub fn wall_order(order: &str) -> anyhow::Result<()> {
    let value = rotate_order_value(order).ok_or_else(|| {
        anyhow::anyhow!("未知轮播顺序 {order}，可选 name / random")
    })?;
    apply_config_patch(|text| {
        yl_core::toml_patch::set_str(text, "wallpaper", "rotate_order", value)
    })
}

/// 把用户输入的轮播顺序归一化成配置里的取值。
///
/// 抽成纯函数是为了可测：命令本身要读写文件，没法在单测里跑，
/// 但「哪些输入合法、映射成什么」必须能断言。
fn rotate_order_value(order: &str) -> Option<&'static str> {
    match order.trim() {
        "name" => Some("name"),
        "random" => Some("random"),
        _ => None,
    }
}

/// 生成一张程序化简约壁纸。
///
/// 输出固定是 PNG：`png::encode` 用的是存储模式（不压缩），所以文件比常见
/// 壁纸大不少——换来的是零依赖。要更小的文件，拿别的工具压一下即可，像素
/// 内容不受影响。
pub fn wall_generate(
    style: &str,
    size: Option<&str>,
    seed: u64,
    out: Option<&str>,
    set: bool,
) -> anyhow::Result<()> {
    let style = yl_core::wallgen::Style::parse(style).ok_or_else(|| {
        let names: Vec<&str> = yl_core::wallgen::Style::ALL
            .iter()
            .map(|style| style.name())
            .collect();
        anyhow::anyhow!("未知风格 {style}，可选：{}", names.join(" / "))
    })?;
    let (width, height) = match size {
        Some(text) => parse_wall_size(text)?,
        None => current_output_size()?,
    };

    let image = yl_core::wallgen::generate(
        style,
        width,
        height,
        seed,
        wallpaper_base_color(),
    );
    let path = match out {
        Some(text) => paths::expand_tilde(text),
        None => paths::generated_dir()
            .join(format!("wallpaper-{}-{seed}.png", style.name())),
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("创建目录 {} 失败", parent.display()))?;
    }
    let bytes = yl_core::png::encode(&image);
    std::fs::write(&path, &bytes)
        .with_context(|| format!("写入 {} 失败", path.display()))?;
    println!(
        "已生成 {}×{} 的 {} 风格壁纸：{}（{:.1} MB）",
        image.width,
        image.height,
        style.name(),
        path.display(),
        bytes.len() as f64 / 1_048_576.0
    );

    if set {
        wall_set(&path.to_string_lossy())?;
    }
    Ok(())
}

/// 解析 `宽x高`，上限与 `wallgen::MAX_SIDE` 一致，提前拦住手滑的尺寸。
fn parse_wall_size(text: &str) -> anyhow::Result<(u32, u32)> {
    let (width, height) = text
        .split_once(['x', 'X'])
        .ok_or_else(|| anyhow::anyhow!("尺寸格式应为 宽x高，如 3840x2160"))?;
    let width: u32 = width
        .trim()
        .parse()
        .map_err(|_| anyhow::anyhow!("宽度不是数字：{width}"))?;
    let height: u32 = height
        .trim()
        .parse()
        .map_err(|_| anyhow::anyhow!("高度不是数字：{height}"))?;
    let max = yl_core::wallgen::MAX_SIDE;
    if width == 0 || height == 0 {
        anyhow::bail!("尺寸需大于 0");
    }
    if width > max || height > max {
        anyhow::bail!("单边最多 {max} 像素");
    }
    Ok((width, height))
}

/// 当前最大显示器的逻辑分辨率，作为缺省生成尺寸。
///
/// 取逻辑而不是物理尺寸：`yld` 按逻辑坐标提交壁纸缓冲区，两者一致时
/// 生成出来的图和屏幕是 1:1，不用缩放。
fn current_output_size() -> anyhow::Result<(u32, u32)> {
    let outputs = query_niri_outputs()?;
    let mut width = 0;
    let mut height = 0;
    for output in &outputs {
        let Some(mode) = output.current_mode else {
            continue;
        };
        let scale = if output.scale > 0.0 {
            output.scale
        } else {
            1.0
        };
        width = width.max((mode.width as f64 / scale).round() as u32);
        height = height.max((mode.height as f64 / scale).round() as u32);
    }
    if width == 0 || height == 0 {
        return Ok((2560, 1440));
    }
    Ok((width, height))
}

/// 生成壁纸的基准色：优先用配置里的主题种子色，和 `yld` 的兜底同一套规则。
fn wallpaper_base_color() -> yl_core::color::Rgb {
    let configured = support::load_config().ok().and_then(|config| {
        config
            .theme
            .seeds
            .into_iter()
            .find_map(|value| yl_core::color::Rgb::from_hex(&value))
    });
    configured.unwrap_or(yl_core::palette::DEFAULT_SEEDS[0])
}

/// 开关夜间色温。
pub fn night_enabled(enabled: bool) -> anyhow::Result<()> {
    let response = transport::send_request(&Request::SetNight { enabled })
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    report(response)
}

/// 设置夜间色温值。
pub fn night_temp(kelvin: u32) -> anyhow::Result<()> {
    let response = transport::send_request(&Request::SetNightTemp { kelvin })
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    report(response)
}

/// 让守护重新渲染并热重载全部组件。
pub fn reload() -> anyhow::Result<()> {
    let response = transport::send_request(&Request::Reload)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    report(response)
}

fn report(response: Response) -> anyhow::Result<()> {
    match response {
        Response::Ok { message } => {
            println!("{message}");
            Ok(())
        }
        Response::Error { message } => anyhow::bail!("{message}"),
        Response::Status(status) => {
            print_status(&status);
            Ok(())
        }
        Response::Clipboard { entries } => {
            println!("剪贴板历史 {} 条", entries.len());
            Ok(())
        }
        _ => {
            println!("操作已完成");
            Ok(())
        }
    }
}

/// 打印守护状态。
pub fn ipc_status() -> anyhow::Result<()> {
    let response = transport::send_request(&Request::Status)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    match response {
        Response::Status(status) => {
            print_status(&status);
            Ok(())
        }
        Response::Error { message } => anyhow::bail!("{message}"),
        Response::Ok { message } => {
            println!("{message}");
            Ok(())
        }
        Response::Clipboard { entries } => {
            println!("剪贴板历史 {} 条", entries.len());
            Ok(())
        }
        Response::Power(state) => {
            print_power(&state);
            Ok(())
        }
        Response::Outputs { outputs } => {
            println!("显示器 {} 个", outputs.len());
            Ok(())
        }
    }
}

/// 让守护在深色 / 浅色之间切换主题。
///
/// 与快捷面板「主题」磁贴走同一个请求，切换后会重渲染派生配置并广播重载，
/// 因此命令行验证的结果与点磁贴完全一致。
pub fn ipc_theme() -> anyhow::Result<()> {
    let response = transport::send_request(&Request::ToggleTheme)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    match response {
        Response::Ok { message } => {
            println!("{message}");
            Ok(())
        }
        Response::Error { message } => anyhow::bail!("{message}"),
        _ => Ok(()),
    }
}

/// 打印电源状态，台式机与笔记本分别显示不同字段。
///
/// `yld` 没跑时退回 sysfs 直读：读到的数值与守护完全同源（都走
/// `yl_core::power::sysfs`），只是没有 logind 上报的盖子状态与外接屏信息。
pub fn ipc_power() -> anyhow::Result<()> {
    let response = match transport::send_request(&Request::PowerStatus) {
        Ok(response) => response,
        Err(_) => {
            println!("yld 未运行，以下为 sysfs 直读结果");
            let state = local_power_state()?;
            print_power(&state);
            return Ok(());
        }
    };
    match response {
        Response::Power(state) => {
            print_power(&state);
            Ok(())
        }
        Response::Error { message } => anyhow::bail!("{message}"),
        Response::Ok { message } => {
            println!("{message}");
            Ok(())
        }
        Response::Status(status) => {
            print_status(&status);
            Ok(())
        }
        Response::Clipboard { entries } => {
            println!("剪贴板历史 {} 条", entries.len());
            Ok(())
        }
        Response::Outputs { outputs } => {
            println!("显示器 {} 个", outputs.len());
            Ok(())
        }
    }
}

/// 不经守护，直接从 sysfs 组装一份电源状态。
///
/// 盖子与外接屏是 logind / niri 才有的信息，这里按「盖子打开、无外接屏」
/// 处理——不会影响电量与供电来源这两个用户真正关心的字段。
fn local_power_state() -> anyhow::Result<PowerState> {
    use yl_core::power::sysfs;
    let config = support::load_config()?;
    let capabilities = sysfs::scan_capabilities();
    let batteries = sysfs::scan_batteries();
    let ac_online = sysfs::scan_ac_online();
    let snapshot = sysfs::summarize(&batteries, ac_online, false, false);
    Ok(PowerState::assemble(&config.power, &capabilities, snapshot))
}

/// 打印当前连接的显示器与支持的模式。
///
/// 与电源同理：守护没跑就直接问 niri。`niri msg --json outputs` 是
/// 客户端唯一能拿到模式列表的途径，这条回退让 `yl display list` 在
/// 只跑 niri 的精简环境里也能用。
pub fn ipc_outputs() -> anyhow::Result<()> {
    let response = match transport::send_request(&Request::Outputs) {
        Ok(response) => response,
        Err(_) => {
            let outputs = query_niri_outputs()?;
            print_outputs(&outputs);
            return Ok(());
        }
    };
    match response {
        Response::Outputs { outputs } => {
            print_outputs(&outputs);
            Ok(())
        }
        Response::Error { message } => anyhow::bail!("{message}"),
        Response::Ok { message } => {
            println!("{message}");
            Ok(())
        }
        Response::Status(status) => {
            print_status(&status);
            Ok(())
        }
        Response::Clipboard { entries } => {
            println!("剪贴板历史 {} 条", entries.len());
            Ok(())
        }
        Response::Power(state) => {
            print_power(&state);
            Ok(())
        }
    }
}

/// 调用 `niri msg --json outputs` 并解析。
///
/// niri 不在 PATH 里时给出明确提示，而不是把「命令找不到」这种底层错误
/// 直接抛给用户。
fn query_niri_outputs() -> anyhow::Result<Vec<yl_core::display::OutputInfo>> {
    if support::which("niri").is_none() {
        anyhow::bail!(
            "未找到 niri，无法查询显示器；请确认已在 niri 会话中运行"
        );
    }
    let json = support::run_capture("niri", &["msg", "--json", "outputs"])?;
    yl_core::display::from_niri_json(&json)
        .map_err(|error| anyhow::anyhow!("解析 niri 输出失败：{error}"))
}

fn print_outputs(outputs: &[yl_core::display::OutputInfo]) {
    if outputs.is_empty() {
        println!("未检测到显示器");
        return;
    }
    for output in outputs {
        let current = output
            .current_mode
            .map(|mode| mode.to_config_string())
            .unwrap_or_else(|| "未知模式".into());
        support::print_kv(
            &output.name,
            &format!("{current} @ {:.2}x", output.scale),
        );
        for mode in &output.modes {
            println!("    {}", mode.to_config_string());
        }
    }
}

/// 列出系统中已安装的光标主题。
///
/// 光标主题由合成器按 `XCURSOR_THEME` 选择，所以这里只负责「有什么可选」，
/// 具体切换靠写回 `config.toml` 再让 niri 重载。
pub fn cursor_list() -> anyhow::Result<()> {
    let themes =
        yl_core::cursor::list_themes(&yl_core::cursor::default_roots());
    if themes.is_empty() {
        println!("未找到光标主题，可安装如 bibata-cursor-theme");
        return Ok(());
    }
    let current = support::load_config()
        .ok()
        .map(|config| config.cursor.theme);
    for theme in &themes {
        let mark = if current.as_deref() == Some(theme.name.as_str()) {
            " *"
        } else {
            ""
        };
        let origin = if theme.system { "系统" } else { "用户" };
        println!("{}{}  ({origin})", theme.name, mark);
    }
    Ok(())
}

/// 切换光标主题：校验存在性后写回配置。
///
/// 只允许已安装的主题，避免配置里写一个不存在的名字导致光标直接退回默认箭头，
/// 用户却以为设置生效了。
pub fn cursor_set(theme: &str) -> anyhow::Result<()> {
    if !yl_core::cursor::is_valid_name(theme) {
        anyhow::bail!("非法的主题名：{theme}");
    }
    let available =
        yl_core::cursor::list_themes(&yl_core::cursor::default_roots());
    if !available.iter().any(|item| item.name == theme) {
        let names: Vec<&str> =
            available.iter().map(|item| item.name.as_str()).collect();
        let hint = if names.is_empty() {
            "（未安装任何主题）".to_string()
        } else {
            names.join(", ")
        };
        anyhow::bail!("未安装主题 {theme}，可用：{hint}");
    }
    apply_config_patch(|text| {
        yl_core::toml_patch::set_str(text, "cursor", "theme", theme)
    })
}

/// 设置光标大小（像素），niri 会作为 `XCURSOR_SIZE` 传给客户端。
pub fn cursor_size(px: u8) -> anyhow::Result<()> {
    let size = px.clamp(16, 64);
    if size != px {
        println!("光标大小已钳到 {size}（允许范围 16–64）");
    }
    apply_config_patch(|text| {
        yl_core::toml_patch::set_int(text, "cursor", "size", size as i64)
    })
}

/// 列出显示器与可选模式，等价于 `yl ipc outputs`。
pub fn display_list() -> anyhow::Result<()> {
    ipc_outputs()
}

/// 为某个显示器指定模式，写回 `[[display.outputs]]` 对应条目。
///
/// 若该显示器还没有配置条目，会在 `display` 段内新建一条，其余键保持默认，
/// 这样 `yl display set DP-1 2560x1440@165` 一条命令就能让新显示器进入配置。
pub fn display_set(name: &str, mode: &str) -> anyhow::Result<()> {
    let name = require_output_name(name)?;
    let parsed = yl_core::display::Mode::parse(mode).ok_or_else(|| {
        anyhow::anyhow!("无法解析模式 {mode}，格式应为 宽x高@刷新率")
    })?;
    let canonical = parsed.to_config_string();
    apply_config_patch(|text| {
        yl_core::toml_patch::set_str_in_array_entry(
            text,
            "display.outputs",
            "name",
            name,
            "mode",
            &canonical,
        )
    })?;
    println!("{name} 已设为 {canonical}，niri 重载后生效");
    Ok(())
}

/// 设置显示器缩放。缩放会改变逻辑分辨率，因此这里与模式分开成两条命令，
/// 避免一个命令里改两件事、失败时不知道哪一半生效。
pub fn display_scale(name: &str, scale: f64) -> anyhow::Result<()> {
    let name = require_output_name(name)?;
    let rounded = round_scale(scale)
        .ok_or_else(|| anyhow::anyhow!("缩放需在 0.5–4.0 之间"))?;
    apply_config_patch(|text| {
        yl_core::toml_patch::set_float_in_array_entry(
            text,
            "display.outputs",
            "name",
            name,
            "scale",
            rounded,
        )
    })?;
    println!("{name} 缩放已设为 {rounded}，niri 重载后生效");
    Ok(())
}

/// 校验并规整缩放值：范围 0.5–4.0，保留三位小数。
///
/// 三位小数是 niri 的实际精度上限；写更多位只会在渲染出的 KDL 里
/// 出现浮点尾巴，对用户没有意义。
fn round_scale(scale: f64) -> Option<f64> {
    if !scale.is_finite() || !(0.5..=4.0).contains(&scale) {
        return None;
    }
    Some((scale * 1000.0).round() / 1000.0)
}

/// 设置 HDR：`auto` 交回硬件判断，`on` / `off` 显式指定。
///
/// `auto` 是默认值且不写进渲染结果，所以这条命令的语义是「把决定权还给 yl」，
/// 而不是「关闭 HDR」——后者要用 `off`。
pub fn display_hdr(name: &str, state: &str) -> anyhow::Result<()> {
    let name = require_output_name(name)?;
    let value = hdr_state_value(state).ok_or_else(|| {
        anyhow::anyhow!("未知 HDR 状态 {state}，可选 auto / on / off")
    })?;
    apply_config_patch(|text| {
        yl_core::toml_patch::set_str_in_array_entry(
            text,
            "display.outputs",
            "name",
            name,
            "hdr",
            value,
        )
    })?;
    println!("{name} HDR 已设为 {value}");
    Ok(())
}

fn hdr_state_value(state: &str) -> Option<&'static str> {
    match state.trim() {
        "auto" => Some("auto"),
        "on" => Some("on"),
        "off" => Some("off"),
        _ => None,
    }
}

fn require_output_name(name: &str) -> anyhow::Result<&str> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        anyhow::bail!("显示器名称不能为空");
    }
    Ok(trimmed)
}

/// 写回配置 → 重新渲染派生文件 → 通知守护热重载。
///
/// 三步缺一不可：只写配置的话 niri 与各组件都不会感知；只渲染不重载的话
/// 运行中的组件仍用旧配色。守护没跑时降级为提示，不算失败。
fn apply_config_patch(
    patch: impl FnOnce(&str) -> String,
) -> anyhow::Result<()> {
    let config_path = paths::config_file();
    let text = std::fs::read_to_string(&config_path)
        .with_context(|| format!("读取 {} 失败", config_path.display()))?;
    let patched = patch(&text);
    if patched == text {
        println!("配置未变化");
        return Ok(());
    }
    paths::atomic_write(&config_path, &patched)?;
    crate::cmd_config::render(false)?;
    match transport::send_request(&Request::Reload) {
        Ok(response) => report(response)?,
        Err(_) => println!("已写入配置并重新渲染，yld 未运行，启动后自动生效"),
    }
    Ok(())
}

fn print_power(state: &PowerState) {
    let form = if state.is_laptop() {
        "笔记本"
    } else {
        "台式机"
    };
    support::print_kv("机型", form);
    let source = if state.snapshot.on_battery {
        "电池"
    } else {
        "外接电源"
    };
    support::print_kv("供电", source);
    support::print_kv("电量", &format!("{}%", state.snapshot.percent));
    support::print_kv(
        "充电",
        if state.snapshot.charging {
            "充电中"
        } else {
            "未充电"
        },
    );
    if state.capabilities.lid {
        support::print_kv(
            "盖子",
            if state.snapshot.lid_closed {
                "已合上"
            } else {
                "已打开"
            },
        );
    }
    support::print_kv(
        "空闲挂起",
        if state.idle_suspend_allowed {
            "允许"
        } else {
            "已禁用（台式机默认）"
        },
    );
    if state.capabilities.battery {
        support::print_kv(
            "充电上限可写",
            if state.charge_limit_writable {
                "是"
            } else {
                "否"
            },
        );
    }
    if state.capabilities.backlight {
        support::print_kv("背光", "可调");
    }
    if state.capabilities.platform_profile {
        support::print_kv("性能模式", "可切");
    }
}

fn print_status(status: &Status) {
    support::print_kv("版本", &status.version);
    support::print_kv("运行时长", &format!("{} 秒", status.uptime_secs));
    support::print_kv("壁纸", &status.wallpaper);
    support::print_kv(
        "夜间色温",
        &format!(
            "{}（{}K）",
            if status.night_enabled { "开" } else { "关" },
            status.night_temp
        ),
    );
    support::print_kv("剪贴板条目", &status.clipboard_entries.to_string());
    support::print_kv("状态栏后端", &status.bar_backend);
    support::print_kv("主题", if status.dark { "深色" } else { "浅色" });
}

/// 唤起面板：优先让常驻的 `yl-panel` 显示，否则直接拉起进程。
///
/// `anchor` 为 `Some` 时浮层贴着状态栏被点的图标弹出，`None` 交给合成器居中。
pub fn panel(
    view: Option<String>,
    anchor: Option<yl_ipc::Anchor>,
) -> anyhow::Result<()> {
    let view = view.unwrap_or_else(|| "launcher".to_string());
    let request = match anchor {
        Some(anchor) => ComponentRequest::ShowAnchored {
            view: view.clone(),
            anchor,
        },
        None => ComponentRequest::Show { view: view.clone() },
    };

    match transport::send_component_now(Component::Panel, &request) {
        Ok(_) => {
            eprintln!("[yl][trace] 已转交常驻 yl-panel：{request:?}");
            return Ok(());
        }
        Err(error) => {
            eprintln!("[yl][trace] 转交失败（{error}），改为拉起新进程");
        }
    }

    let binary = support::sibling_binary("yl-panel").ok_or_else(|| {
        anyhow::anyhow!("未找到 yl-panel，请先构建 workspace")
    })?;
    let mut args = vec![view];
    if let Some(anchor) = anchor {
        args.extend([
            String::from("--right"),
            anchor.right.to_string(),
            String::from("--top"),
            anchor.top.to_string(),
            String::from("--screen"),
            anchor.screen.to_string(),
        ]);
        if anchor.left {
            args.push(String::from("--left"));
        }
    }
    support::spawn_detached(&binary, &args)
}

/// 锁定屏幕。
pub fn lock() -> anyhow::Result<()> {
    let binary = support::sibling_binary("yl-lock")
        .ok_or_else(|| anyhow::anyhow!("未找到 yl-lock，请先构建 workspace"))?;
    support::spawn_detached(&binary, &[])
}

/// 打开文件管理器。
///
/// 已有实例时通过 IPC 把它唤到前台并跳到目标目录；否则拉起新进程。
pub fn files(path: Option<String>) -> anyhow::Result<()> {
    if let Some(path) = &path {
        let request = ComponentRequest::Show { view: path.clone() };
        if transport::send_component_now(Component::Files, &request).is_ok() {
            return Ok(());
        }
    } else if transport::send_component_now(
        Component::Files,
        &ComponentRequest::Show {
            view: String::new(),
        },
    )
    .is_ok()
    {
        return Ok(());
    }

    let binary = support::sibling_binary("yl-files").ok_or_else(|| {
        anyhow::anyhow!("未找到 yl-files，请先构建 workspace")
    })?;
    let args: Vec<String> = path.into_iter().collect();
    support::spawn_detached(&binary, &args)
}

/// 打开系统设置。
pub fn settings() -> anyhow::Result<()> {
    if transport::send_component_now(
        Component::Settings,
        &ComponentRequest::Show {
            view: String::new(),
        },
    )
    .is_ok()
    {
        return Ok(());
    }

    let binary = support::sibling_binary("yl-settings").ok_or_else(|| {
        anyhow::anyhow!("未找到 yl-settings，请先构建 workspace")
    })?;
    support::spawn_detached(&binary, &[])
}

/// 打开任务管理器。
pub fn monitor() -> anyhow::Result<()> {
    if transport::send_component_now(
        Component::Monitor,
        &ComponentRequest::Show {
            view: String::new(),
        },
    )
    .is_ok()
    {
        return Ok(());
    }

    let binary = support::sibling_binary("yl-monitor").ok_or_else(|| {
        anyhow::anyhow!("未找到 yl-monitor，请先构建 workspace")
    })?;
    support::spawn_detached(&binary, &[])
}

/// 打开文本编辑器。
pub fn note(path: Option<String>) -> anyhow::Result<()> {
    if let Some(path) = &path {
        let request = ComponentRequest::Show { view: path.clone() };
        if transport::send_component_now(Component::Note, &request).is_ok() {
            return Ok(());
        }
    } else if transport::send_component_now(
        Component::Note,
        &ComponentRequest::Show {
            view: String::new(),
        },
    )
    .is_ok()
    {
        return Ok(());
    }

    let binary = support::sibling_binary("yl-note")
        .ok_or_else(|| anyhow::anyhow!("未找到 yl-note，请先构建 workspace"))?;
    let args: Vec<String> = path.into_iter().collect();
    support::spawn_detached(&binary, &args)
}

/// 打开图片查看器。
pub fn pic(path: Option<String>) -> anyhow::Result<()> {
    if let Some(path) = &path {
        let request = ComponentRequest::Show { view: path.clone() };
        if transport::send_component_now(Component::Pic, &request).is_ok() {
            return Ok(());
        }
    } else if transport::send_component_now(
        Component::Pic,
        &ComponentRequest::Show {
            view: String::new(),
        },
    )
    .is_ok()
    {
        return Ok(());
    }

    let binary = support::sibling_binary("yl-pic")
        .ok_or_else(|| anyhow::anyhow!("未找到 yl-pic，请先构建 workspace"))?;
    let args: Vec<String> = path.into_iter().collect();
    support::spawn_detached(&binary, &args)
}

/// 打开音乐播放器。
pub fn music(path: Option<String>) -> anyhow::Result<()> {
    if let Some(path) = &path {
        let request = ComponentRequest::Show { view: path.clone() };
        if transport::send_component_now(Component::Music, &request).is_ok() {
            return Ok(());
        }
    } else if transport::send_component_now(
        Component::Music,
        &ComponentRequest::Show {
            view: String::new(),
        },
    )
    .is_ok()
    {
        return Ok(());
    }

    let binary = support::sibling_binary("yl-music").ok_or_else(|| {
        anyhow::anyhow!("未找到 yl-music，请先构建 workspace")
    })?;
    let args: Vec<String> = path.into_iter().collect();
    support::spawn_detached(&binary, &args)
}

/// 打开视频播放器。
pub fn video(path: Option<String>) -> anyhow::Result<()> {
    if let Some(path) = &path {
        let request = ComponentRequest::Show { view: path.clone() };
        if transport::send_component_now(Component::Video, &request).is_ok() {
            return Ok(());
        }
    } else if transport::send_component_now(
        Component::Video,
        &ComponentRequest::Show {
            view: String::new(),
        },
    )
    .is_ok()
    {
        return Ok(());
    }

    let binary = support::sibling_binary("yl-video").ok_or_else(|| {
        anyhow::anyhow!("未找到 yl-video，请先构建 workspace")
    })?;
    let args: Vec<String> = path.into_iter().collect();
    support::spawn_detached(&binary, &args)
}

/// 录屏控制。`stop` / `pause` / `resume` 只在组件已运行时生效，
/// 避免误按快捷键拉出一个空窗口。
pub fn record(action: &str) -> anyhow::Result<()> {
    let request = ComponentRequest::Show {
        view: action.to_string(),
    };
    if transport::send_component_now(Component::Record, &request).is_ok() {
        return Ok(());
    }
    if matches!(action, "stop" | "pause" | "resume") {
        return Ok(());
    }

    let binary = support::sibling_binary("yl-record").ok_or_else(|| {
        anyhow::anyhow!("未找到 yl-record，请先构建 workspace")
    })?;
    support::spawn_detached(&binary, &[action.to_string()])
}

/// 把 `[wallpaper]` 段里的 `path` 替换为新值，并把来源切成 `file`。
///
/// 只写 `path` 是不够的：`source` 还是 `builtin` 时守护会继续按内置风格铺图，
/// 用户刚选的图片就永远看不到。
pub fn patch_wallpaper_path(text: &str, new_path: &str) -> String {
    let normalized = new_path.replace('\\', "/");
    let patched =
        yl_core::toml_patch::set_str(text, "wallpaper", "path", &normalized);
    yl_core::toml_patch::set_str(&patched, "wallpaper", "source", "file")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
version = 1

[wallpaper]
backend = \"yl\"
path = \"~/old.png\"
transition = \"fade\"

[bar]
height = 38
";

    #[test]
    fn patch_replaces_existing_path() {
        let patched = patch_wallpaper_path(SAMPLE, "/new/a.png");
        assert!(patched.contains("path = \"/new/a.png\""));
        assert!(!patched.contains("~/old.png"));
        assert!(patched.contains("height = 38"), "其余段落必须保留");
    }

    #[test]
    fn patch_result_still_parses() {
        let patched = patch_wallpaper_path(SAMPLE, "/new/a.png");
        let config = yl_core::Config::from_toml_str(&patched).unwrap();
        assert_eq!(config.wallpaper.path, "/new/a.png");
        assert_eq!(config.wallpaper.source, yl_core::config::WallSource::File);
    }

    #[test]
    fn patch_inserts_when_key_missing() {
        let text = "version = 1\n\n[wallpaper]\nbackend = \"yl\"\n";
        let patched = patch_wallpaper_path(text, "/x.png");
        let config = yl_core::Config::from_toml_str(&patched).unwrap();
        assert_eq!(config.wallpaper.path, "/x.png");
    }

    #[test]
    fn patch_appends_section_when_absent() {
        let text = "version = 1\n";
        let patched = patch_wallpaper_path(text, "/y.png");
        let config = yl_core::Config::from_toml_str(&patched).unwrap();
        assert_eq!(config.wallpaper.path, "/y.png");
    }

    #[test]
    fn patch_normalizes_backslashes() {
        let patched = patch_wallpaper_path(SAMPLE, "C:\\wall\\a.png");
        assert!(patched.contains("path = \"C:/wall/a.png\""));
    }

    #[test]
    fn rotate_order_accepts_only_known_values() {
        assert_eq!(rotate_order_value("name"), Some("name"));
        assert_eq!(rotate_order_value(" random "), Some("random"));
        assert_eq!(rotate_order_value("shuffle"), None);
        assert_eq!(rotate_order_value(""), None);
    }

    #[test]
    fn hdr_state_accepts_three_states() {
        assert_eq!(hdr_state_value("auto"), Some("auto"));
        assert_eq!(hdr_state_value("on"), Some("on"));
        assert_eq!(hdr_state_value("off"), Some("off"));
        assert_eq!(hdr_state_value("yes"), None);
    }

    #[test]
    fn scale_is_rounded_and_bounded() {
        assert_eq!(round_scale(1.0), Some(1.0));
        assert_eq!(round_scale(1.23456), Some(1.235));
        assert_eq!(round_scale(0.5), Some(0.5));
        assert_eq!(round_scale(4.0), Some(4.0));
        assert_eq!(round_scale(0.4), None);
        assert_eq!(round_scale(4.5), None);
        assert_eq!(round_scale(f64::NAN), None);
        assert_eq!(round_scale(f64::INFINITY), None);
    }

    #[test]
    fn blank_output_name_is_rejected() {
        assert!(require_output_name("DP-1").is_ok());
        assert!(require_output_name("  ").is_err());
    }
}
