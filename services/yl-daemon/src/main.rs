//! yld —— yl-niri 的统一常驻守护。
//!
//! 目前承载壁纸与剪贴板历史：为每个 output 建一张 BACKGROUND 层表面，把
//! `png::decode` + `raster::cover` 的结果提交到 `wl_shm`；按配置定时轮播；
//! 剪贴板历史落在 `~/.config/yl-niri/clip/`；`yl` 发来的请求在这里落地。
//!
//! 空闲服务也在这里：订阅合成器的 `ext-idle-notify-v1`，到点后按
//! `[idle]` 配置变暗、锁屏或挂起。夜间色温同样在这一轮里落地：把
//! `[night]` 折算成 gamma 表交给 `wlr-gamma-control`，合成器不支持时降级
//! 为「不做色温调节」。
//!
//! 主循环只有一个：Wayland 事件、IPC 请求、轮播计时、配置变化全部在这一轮
//! 里处理。单线程是刻意选择：壁纸切换是低频事件，多线程带来的共享状态同步
//! 成本远大于收益。

mod clipboard;
mod idle;
mod night;
mod rotate;
mod socket;
mod wall;

use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use yl_core::color::Rgb;
use yl_core::config::{BarBackend, Config, ThemeMode, Transform};
use yl_core::display::{Mode, OutputInfo};
use yl_core::idle::{Policy, Scheduler};
use yl_core::palette;
use yl_core::paths;
use yl_core::power::{self, PowerState};
use yl_core::preset;
use yl_core::render::{render_all, write_all, RenderInput};
use yl_core::theme;
use yl_core::wallgen;
use yl_core::wallpaper;
use yl_ipc::transport;
use yl_ipc::{Component, ComponentRequest, Request, Response, Status};
use yl_wayland::{App, Event};

use crate::clipboard::Store;
use crate::idle::Actor;
use crate::night::Actor as NightActor;
use crate::rotate::Rotator;
use crate::wall::Wall;

/// 没有唤醒管道时的兜底轮询上限。
///
/// 唤醒管道创建失败时，IPC 请求只能靠轮询取走，这个上限就是 `yl` 命令的
/// 最大延迟。正常路径用 [`IDLE_WAIT_MS`]，不会走到这里。
const TICK_MS: u32 = 200;

/// 配置文件的轮询间隔。一次 `stat` 比引入 inotify 依赖划算得多。
const CONFIG_POLL: Duration = Duration::from_secs(1);

/// 有唤醒管道时的空闲等待上限，与 [`CONFIG_POLL`] 对齐。
///
/// IPC 请求由唤醒管道叫醒、壁纸轮换按自身到期时刻驱动，剩下唯一需要周期
/// 醒来的就是配置轮询，所以上限取轮询间隔即可：空闲时从每秒 5 次降到 1 次。
const IDLE_WAIT_MS: u32 = 1000;

fn main() -> ExitCode {
    // 先抢 socket 再建守护：抢不到说明已经有实例在跑，此时还去连合成器、
    // 铺壁纸、写 gamma，等于第二个实例短暂地接管一遍桌面再退出。
    let requests = match socket::spawn() {
        Ok(requests) => requests,
        Err(yl_ipc::IpcError::AlreadyRunning(path)) => {
            eprintln!("yld: 已有实例在监听 {path}，本次启动放弃");
            return ExitCode::FAILURE;
        }
        Err(other) => {
            eprintln!("yld: IPC 监听启动失败：{other}");
            return ExitCode::FAILURE;
        }
    };
    match Daemon::new().and_then(|mut daemon| daemon.run(requests)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("yld: {message}");
            ExitCode::FAILURE
        }
    }
}

/// 守护进程的全部状态。
struct Daemon {
    app: App,
    wall: Wall,
    clip: Store,
    config: Config,
    rotate: Rotator,
    idle: Scheduler,
    actor: Actor,
    night: NightActor,
    /// 合成器是否已接受空闲订阅。为 `false` 时不再重复尝试，避免每次重载配置
    /// 都刷一条同样的错误。
    idle_ready: bool,
    /// 上一次看到的配置文件修改时间，用来判断是否被外部改写。
    stamp: Option<SystemTime>,
    started: Instant,
}

impl Daemon {
    fn new() -> Result<Self, String> {
        let config = load_config()?;
        let mut app = App::connect().map_err(|error| error.to_string())?;
        let mut wall = Wall::new();
        wall.rebuild(&mut app);

        let rotate = Rotator::new(
            config.wallpaper.auto_rotate,
            config.wallpaper.rotate_minutes,
            Instant::now(),
        );
        let idle = Scheduler::new(Policy::from_idle(&config.idle));
        let mut daemon = Self {
            app,
            wall,
            clip: Store::load(),
            config,
            rotate,
            idle,
            actor: Actor::new(),
            night: NightActor::new(),
            idle_ready: false,
            stamp: config_stamp(),
            started: Instant::now(),
        };
        daemon.apply_config_wallpaper();
        daemon.subscribe_idle();
        daemon.apply_config_night();
        // 启动时派生文件可能落后于 config.toml（用户手改过配置、组件还没被
        // `yl render` 刷新），这里按当前壁纸重算一遍，保证组件读到的是新色板。
        if let Err(message) = daemon.render_configs() {
            eprintln!("yld: {message}");
        }
        // 已经跑起来的组件读的是磁盘上的旧文件，启动时统一推一次重载。
        notify_components();
        Ok(daemon)
    }

    fn run(&mut self, requests: socket::Requests) -> Result<(), String> {
        let mut config_checked = Instant::now();
        // 请求一到就写唤醒管道：主循环能一直阻塞，不必为「有没有新请求」
        // 按固定节拍醒来。管道没建起来才退回兜底轮询。
        let idle_wait = match requests.wake_fd() {
            Some(fd) => {
                self.app.add_wake_fd(fd);
                IDLE_WAIT_MS
            }
            None => TICK_MS,
        };

        loop {
            let timeout = match self.rotate.remaining(Instant::now()) {
                Some(wait) => wait.as_millis().min(idle_wait as u128) as u32,
                None => idle_wait,
            };
            let events =
                self.app.pump(timeout).map_err(|error| error.to_string())?;
            for event in events {
                self.on_event(event);
            }

            while let Ok(incoming) = requests.try_recv() {
                let (response, quit) = self.handle(incoming.request);
                let _ = incoming.reply.send(response);
                if quit {
                    // 退出前把 gamma 表还原，否则 `yld` 重启的间隙屏幕会停在偏色。
                    if let Err(message) = self.night.restore(&mut self.app) {
                        eprintln!("yld: {message}");
                    }
                    return Ok(());
                }
            }

            if config_checked.elapsed() >= CONFIG_POLL {
                config_checked = Instant::now();
                let stamp = config_stamp();
                if stamp != self.stamp {
                    self.stamp = stamp;
                    if let Err(message) = self.reload() {
                        eprintln!("yld: {message}");
                    }
                }
            }

            let now = Instant::now();
            if self.rotate.due(now) {
                self.rotate.reset(now);
                if let Response::Error { message } = self.next_wallpaper() {
                    eprintln!("yld: {message}");
                }
            }
        }
    }

    fn on_event(&mut self, event: Event) {
        match event {
            Event::OutputsChanged => {
                self.wall.sync(&mut self.app);
                if let Err(message) = self.wall.reapply(&mut self.app) {
                    eprintln!("yld: {message}");
                }
                // 新接入的屏有自己的 gamma 控制对象，必须重发一次表才会被
                // 调色；「配置没变」的短路判断会把这次机会挡掉，所以走强制路径。
                match self.reapply_night() {
                    Ok(text) if text.is_empty() => {}
                    Ok(text) => eprintln!("yld: {text}"),
                    Err(message) => eprintln!("yld: {message}"),
                }
            }
            Event::Configured { id, width, height } => {
                if let Err(message) =
                    self.wall.configured(&mut self.app, id, width, height)
                {
                    eprintln!("yld: {message}");
                }
            }
            Event::Closed { id } => {
                self.app.destroy_surface(id);
                self.wall.forget(id);
            }
            Event::IdleTimeout { seconds } => self.on_idle(seconds),
            Event::Activity => self.on_activity(),
            _ => {}
        }
    }

    /// 订阅（或重建）空闲通知。合成器不支持时降级为「不做空闲动作」。
    ///
    /// 阈值来自 `Policy::timeouts`：每个启用阶段订阅一次，合成器到点回事件，
    /// 因此主循环不需要自己累计空闲时长。
    fn subscribe_idle(&mut self) {
        let timeouts = self.idle.policy().timeouts();
        match self.app.set_idle_timeouts(&timeouts) {
            Ok(()) => self.idle_ready = true,
            Err(error) => {
                if self.idle_ready {
                    eprintln!("yld: 更新空闲订阅失败：{error}");
                } else {
                    eprintln!(
                        "yld: 合成器不支持空闲通知，空闲策略停用（{error}）"
                    );
                }
                self.idle_ready = false;
            }
        }
    }

    fn on_idle(&mut self, seconds: u32) {
        let Some(action) = self.idle.update(seconds) else {
            return;
        };
        let caps = power::sysfs::scan_capabilities();
        // 成功与失败都记一行：空闲动作一天只发生几次，日志不会刷屏，而
        // 「屏幕为什么没变暗」几乎只能靠这行回溯。
        let message = self
            .actor
            .apply(action, &self.config.power, &caps)
            .unwrap_or_else(|error| format!("未执行：{error}"));
        eprintln!("yld: 空闲 {seconds} 秒，{message}");
    }

    fn on_activity(&mut self) {
        if self.idle.activity().is_none() {
            return;
        }
        if let Err(message) = self.actor.restore() {
            eprintln!("yld: {message}");
        }
    }

    /// 处理一条请求，返回应答与「是否该退出」。
    fn handle(&mut self, request: Request) -> (Response, bool) {
        match request {
            Request::Quit => (
                Response::Ok {
                    message: String::from("yld 退出"),
                },
                true,
            ),
            Request::Status => (Response::Status(self.status()), false),
            Request::SetWallpaper { path } => {
                let target = paths::expand_tilde(&path);
                match self.wall.set(&mut self.app, &target) {
                    Ok(()) => (
                        Response::Ok {
                            message: format!(
                                "壁纸已切换为 {}",
                                target.display()
                            ),
                        },
                        false,
                    ),
                    Err(message) => (Response::Error { message }, false),
                }
            }
            Request::NextWallpaper => (self.next_wallpaper(), false),
            Request::SetBuiltinWallpaper { style } => {
                match wallgen::Style::parse(&style) {
                    Some(style) => (self.set_builtin(style), false),
                    None => (
                        Response::Error {
                            message: format!("未知的内置壁纸风格：{style}"),
                        },
                        false,
                    ),
                }
            }
            Request::ReapplyWallpaper => match self.wall.reapply(&mut self.app)
            {
                Ok(()) => (
                    Response::Ok {
                        message: String::from("壁纸已重新应用"),
                    },
                    false,
                ),
                Err(message) => (Response::Error { message }, false),
            },
            Request::Reload => match self.reload() {
                Ok(()) => {
                    notify_components();
                    (
                        Response::Ok {
                            message: String::from("配置已重载"),
                        },
                        false,
                    )
                }
                Err(message) => (Response::Error { message }, false),
            },
            Request::PowerStatus => {
                (Response::Power(self.power_state()), false)
            }
            Request::Outputs => (
                Response::Outputs {
                    outputs: outputs_of(&self.app),
                },
                false,
            ),
            Request::SetNight { enabled } => (self.set_night(enabled), false),
            Request::ToggleTheme => (self.toggle_theme(), false),
            Request::SetNightTemp { kelvin } => {
                (self.set_night_temp(kelvin), false)
            }
            Request::RefreshClipboard => match self.clip.refresh() {
                Ok(message) => (Response::Ok { message }, false),
                Err(message) => (Response::Error { message }, false),
            },
            Request::ClipboardHistory { limit } => (
                Response::Clipboard {
                    entries: self.clip.previews(limit),
                },
                false,
            ),
            Request::PasteClipboard { index } => match self.clip.paste(index) {
                Ok(message) => (Response::Ok { message }, false),
                Err(message) => (Response::Error { message }, false),
            },
        }
    }

    /// 重新读取配置，并只在壁纸路径变化时重铺。
    ///
    /// 不无条件重铺：`yl wall set` 会先改配置再发请求，两条路径都触发重铺的话
    /// 同一张图会被解码两次。
    fn reload(&mut self) -> Result<(), String> {
        let next = load_config()?;
        let target = paths::expand_tilde(&next.wallpaper.path);
        self.rotate.configure(
            next.wallpaper.auto_rotate,
            next.wallpaper.rotate_minutes,
        );
        let idle_changed = next.idle != self.config.idle;
        let night_changed = next.night != self.config.night;
        self.config = next;
        if idle_changed {
            // 阈值写死在通知对象里，改配置只能整体重建订阅。已应用的阶段保留：
            // 改配置不该让屏幕突然变亮，撤销仍由「用户活动」触发。
            self.idle.configure(Policy::from_idle(&self.config.idle));
            self.subscribe_idle();
        }
        if night_changed {
            match self.apply_night() {
                Ok(text) if text.is_empty() => {}
                Ok(text) => eprintln!("yld: {text}"),
                Err(message) => eprintln!("yld: {message}"),
            }
        }
        if !self.wall_matches(&target) {
            if self.config.wallpaper.uses_file() && target.is_file() {
                self.wall.set(&mut self.app, &target)?;
            } else {
                self.generate_wallpaper(&target);
            }
        }
        // 主题、色板、状态栏配色全部只体现在派生文件里：重载配置后必须自己
        // 再渲染一遍，否则组件重读到的还是旧文件，表现就是「改了没反应」。
        // 渲染失败只记日志：颜色旧一点，比整个重载失败要好。
        if let Err(message) = self.render_configs() {
            eprintln!("yld: {message}");
        }
        Ok(())
    }

    /// 重新渲染派生配置。
    ///
    /// 用当前配置与壁纸构建色板：`[theme].seeds` 显式指定优先，其次壁纸采样，
    /// 最后才是内置默认，与 `yl render` 的口径完全一致。
    fn render_configs(&self) -> Result<(), String> {
        let mut config = self.config.clone();
        yl_core::render::resolve_key_mode(&mut config);
        // 采样结果先落盘：程序化壁纸只在这个进程的内存里，其他组件读不到图片，
        // 只能读这份派生结果来「跟随壁纸」。失败不阻断派生配置的写入。
        match self.wall.sample() {
            Some(sample) => {
                if let Err(error) = yl_core::sample_state::save(sample) {
                    eprintln!("yld: 写入壁纸采样失败：{error}");
                }
            }
            None => yl_core::sample_state::clear(),
        }
        let palette = self.palette();
        let files = render_all(&RenderInput {
            config: &config,
            palette: &palette,
        });
        write_all(&files)
            .map_err(|error| format!("写入派生配置失败：{error}"))?;
        // 启动器条目也一起补：用户删过或换过机器目录时，一次重载就能恢复。
        yl_core::render::write_app_entries()
            .map_err(|error| format!("写入启动器条目失败：{error}"))?;
        Ok(())
    }

    /// 由当前配置与壁纸算出色板。
    ///
    /// 取色优先级由 [`yl_core::preset`] 统一处理：显式种子 > 主题预设 >
    /// 壁纸采样。设了预设时连采样都跳过，省掉一次 64×64 的重采样。
    fn palette(&self) -> palette::Palette {
        let sampled = if preset::uses_wallpaper(&self.config) {
            self.wall.sample().map(|sample| sample.seeds)
        } else {
            None
        };
        palette::generate(&preset::palette_input(
            &self.config,
            theme::effective_dark(self.config.theme.mode, self.wall.luma()),
            sampled,
        ))
    }

    /// 在深色 / 浅色之间切换主题。
    ///
    /// `auto` 下先按壁纸亮度算出实际深浅再取反写成显式模式：用户点一下磁贴
    /// 就是想立刻换色，若继续留在 `auto`，下一次重载会被壁纸亮度改回去。
    fn toggle_theme(&mut self) -> Response {
        let next = if theme::effective_dark(
            self.config.theme.mode,
            self.wall.luma(),
        ) {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        self.config.theme.mode = next;
        self.persist_theme();
        match self.reload() {
            Ok(()) => {
                notify_components();
                Response::Ok {
                    message: format!(
                        "主题已切换为{}",
                        if next == ThemeMode::Dark {
                            "深色"
                        } else {
                            "浅色"
                        }
                    ),
                }
            }
            Err(message) => Response::Error { message },
        }
    }

    /// 把主题模式写回 `config.toml`。
    fn persist_theme(&mut self) {
        let config_path = paths::config_file();
        let Ok(text) = std::fs::read_to_string(&config_path) else {
            return;
        };
        let mode = match self.config.theme.mode {
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
            ThemeMode::Auto => "auto",
        };
        let patched =
            yl_core::toml_patch::set_str(&text, "theme", "mode", mode);
        if let Err(error) = paths::atomic_write(&config_path, &patched) {
            eprintln!("yld: 写回主题失败：{error}");
            return;
        }
        self.stamp = config_stamp();
    }

    /// 启动时按配置铺一次壁纸。
    ///
    /// 文件模式下文件缺失不算错误：按 `wallpaper.generate` 画一张简约壁纸
    /// 顶上，桌面不该因为少了一张图就空着。失败只记录，守护照常运行，
    /// `yl` 仍可换图。
    fn apply_config_wallpaper(&mut self) {
        let target = paths::expand_tilde(&self.config.wallpaper.path);
        if self.config.wallpaper.uses_file() && target.is_file() {
            if let Err(message) = self.wall.set(&mut self.app, &target) {
                eprintln!("yld: {message}");
            }
            return;
        }
        self.generate_wallpaper(&target);
    }

    /// 当前画面是否已经对应配置。
    ///
    /// 程序化壁纸没有文件路径，改为比对风格。来源是 `builtin` 时只看风格：
    /// 即使 `path` 上的旧文件还在，也不该让文件赢——否则在内置风格之间切换
    /// 永远没有效果。来源是 `file` 时优先比文件路径，文件缺失才退回比风格。
    fn wall_matches(&self, target: &std::path::Path) -> bool {
        if self.config.wallpaper.uses_file() && target.is_file() {
            return self.wall.current() == Some(target);
        }
        match (
            self.config.wallpaper.generate_style(),
            self.wall.generated(),
        ) {
            (Some(wanted), Some(showing)) => {
                wanted == showing && self.wall.current().is_none()
            }
            // `generate = "none"`：没有要铺的东西，视为「已经就位」，免得每次
            // 重载都白算一遍。
            (None, _) => true,
            _ => false,
        }
    }

    /// 按配置生成一张程序化壁纸并铺上。
    fn generate_wallpaper(&mut self, target: &std::path::Path) {
        let Some(style) = self.config.wallpaper.generate_style() else {
            if self.config.wallpaper.uses_file() {
                eprintln!(
                    "yld: 壁纸文件不存在，且未配置 generate 兜底：{}",
                    target.display()
                );
            } else {
                eprintln!("yld: 内置壁纸已关闭（generate = \"none\"）");
            }
            return;
        };
        let base = self.wall_base_color();
        match self.wall.set_generated(
            &mut self.app,
            style,
            wallgen::DEFAULT_SEED,
            base,
        ) {
            Ok((width, height)) => eprintln!(
                "yld: 壁纸文件不存在，已生成 {width}×{height} 的 {} 风格壁纸",
                style.name()
            ),
            Err(message) => eprintln!("yld: {message}"),
        }
    }

    /// 生成壁纸用的基准色：与色板同一套取色优先级的主色。
    ///
    /// 这样兜底壁纸和桌面配色是一家的，不会出现「蓝色主题配橙色背景」。基准色
    /// 只由配置决定，不读当前壁纸的采样——否则切一次风格色相就漂一次，锁屏与
    /// 设置缩略图也会和桌面画面脱节。
    fn wall_base_color(&self) -> Rgb {
        preset::wallpaper_base(&self.config)
    }

    /// 启动时按配置应用一次色温。失败只记录：合成器不支持也不该拖垮守护。
    fn apply_config_night(&mut self) {
        match self.apply_night() {
            Ok(text) if text.is_empty() => {}
            Ok(text) => eprintln!("yld: {text}"),
            Err(message) => eprintln!("yld: {message}"),
        }
    }

    /// 让色温动作层按当前配置落地，返回一句可记日志的结果。
    fn apply_night(&mut self) -> Result<String, String> {
        let night = self.config.night.clone();
        self.night.apply(&night, &mut self.app)
    }

    /// 强制重写当前色温，用于 output 列表变化。
    fn reapply_night(&mut self) -> Result<String, String> {
        let night = self.config.night.clone();
        self.night.reapply(&night, &mut self.app)
    }

    /// 开关夜间色温。
    ///
    /// 先改内存配置并写回文件，再落地：即使落地失败（比如合成器不支持），
    /// 下次启动仍是用户想要的状态，不会出现「命令报错、配置却改了一半」。
    fn set_night(&mut self, enabled: bool) -> Response {
        self.config.night.enabled = enabled;
        self.persist_night();
        match self.apply_night() {
            Ok(text) if text.is_empty() => Response::Ok {
                message: format!(
                    "夜间色温已{}",
                    if enabled { "开启" } else { "关闭" }
                ),
            },
            Ok(text) => Response::Ok { message: text },
            Err(message) => Response::Error { message },
        }
    }

    /// 设置夜间色温值。
    ///
    /// 关闭状态下也允许设值：用户常常先调好色温再打开开关，此时只落盘不写
    /// gamma 表，屏幕不会突然变色。
    fn set_night_temp(&mut self, kelvin: u32) -> Response {
        let temp = yl_core::config::Night::clamp_temp(kelvin);
        self.config.night.temp = temp;
        self.persist_night();
        match self.apply_night() {
            Ok(text) if text.is_empty() => Response::Ok {
                message: format!("夜间色温已设为 {temp}K"),
            },
            Ok(text) => Response::Ok { message: text },
            Err(message) => Response::Error { message },
        }
    }

    /// 把夜间色温写回 `config.toml`。
    ///
    /// 与壁纸一样只改对应的两个键，其余内容（注释、顺序、其它节）原样保留。
    /// 写回失败不影响本次生效：运行时状态已经在内存里了。
    fn persist_night(&mut self) {
        let config_path = paths::config_file();
        let Ok(text) = std::fs::read_to_string(&config_path) else {
            return;
        };
        let text = yl_core::toml_patch::set_bool(
            &text,
            "night",
            "enabled",
            self.config.night.enabled,
        );
        let text = yl_core::toml_patch::set_int(
            &text,
            "night",
            "temp",
            self.config.night.temp as i64,
        );
        if let Err(error) = paths::atomic_write(&config_path, &text) {
            eprintln!("yld: 写回夜间色温失败：{error}");
            return;
        }
        self.stamp = config_stamp();
    }

    fn next_wallpaper(&mut self) -> Response {
        let dir = paths::expand_tilde(&self.config.wallpaper.dir);
        let mut images = wallpaper::list_images(&dir);
        images.retain(|path| wall::is_decodable(path));
        let current = self.wall.current().map(|path| path.to_path_buf());
        let next = wallpaper::pick_next(
            &images,
            current.as_deref(),
            self.config.wallpaper.rotate_order,
            seed_now(),
        );
        let Some(path) = next else {
            // 目录里没有图片是常见情况（用户还没往里放图）。此时报错只会让人
            // 以为「点了没反应」，改为在内置风格之间轮换，切一张立刻可见。
            return self.next_builtin();
        };
        match self.wall.set(&mut self.app, &path) {
            Ok(()) => {
                self.persist_wallpaper(&path);
                // 换图会改变亮度与采样色：派生配置与各组件必须一起刷新，
                // 否则自动深浅主题会一直停留在旧壁纸的判断上。
                if let Err(message) = self.render_configs() {
                    eprintln!("yld: {message}");
                }
                notify_components();
                Response::Ok {
                    message: format!("壁纸已切换为 {}", path.display()),
                }
            }
            Err(message) => Response::Error { message },
        }
    }

    /// 把当前壁纸写回 `config.toml`，让轮播进度在重启后不丢。
    ///
    /// 写回失败不影响本次切换：运行时状态已经生效，只是下次启动会回到旧图。
    fn persist_wallpaper(&mut self, path: &std::path::Path) {
        let config_path = paths::config_file();
        let Ok(text) = std::fs::read_to_string(&config_path) else {
            return;
        };
        let value = path.to_string_lossy().replace('\\', "/");
        let patched =
            yl_core::toml_patch::set_str(&text, "wallpaper", "path", &value);
        // 轮播与「下一张」都是在用文件，来源必须跟着改成 file，否则下次重载
        // 会按 builtin 把刚切的图换回内置风格。
        let patched = yl_core::toml_patch::set_str(
            &patched,
            "wallpaper",
            "source",
            "file",
        );
        if let Err(error) = paths::atomic_write(&config_path, &patched) {
            eprintln!("yld: 写回壁纸路径失败：{error}");
            return;
        }
        self.config.wallpaper.path = value;
        self.config.wallpaper.source = yl_core::config::WallSource::File;
        self.stamp = config_stamp();
    }

    /// 壁纸目录为空时的兜底：在内置风格之间轮换一张。
    ///
    /// 当前是本地图片时从第一种风格开始，当前是内置风格时顺延到下一种，
    /// 这样连点几次能依次看到全部风格。
    fn next_builtin(&mut self) -> Response {
        let styles = wallgen::Style::ALL;
        let current = self
            .wall
            .generated()
            .or_else(|| self.config.wallpaper.generate_style());
        let next = match current
            .and_then(|style| styles.iter().position(|item| *item == style))
        {
            Some(index) => styles[(index + 1) % styles.len()],
            None => styles[0],
        };
        self.set_builtin(next)
    }

    /// 切到指定的内置风格：生成、写回配置、重渲染派生配置并通知组件。
    ///
    /// 面板的壁纸菜单直接点名某一种风格，不能借用「下一张」的顺序——否则
    /// 用户点的是「雨夜霓虹」，落到屏幕上的却可能是列表里的下一种。
    fn set_builtin(&mut self, style: wallgen::Style) -> Response {
        let base = self.wall_base_color();
        match self.wall.set_generated(
            &mut self.app,
            style,
            wallgen::DEFAULT_SEED,
            base,
        ) {
            Ok(_) => {
                self.persist_builtin(style);
                if let Err(message) = self.render_configs() {
                    eprintln!("yld: {message}");
                }
                notify_components();
                Response::Ok {
                    message: format!("已切换到内置「{}」壁纸", style.label()),
                }
            }
            Err(message) => Response::Error { message },
        }
    }

    /// 把内置风格写回 `config.toml`，让下次启动与热重载都停在这张图上。
    fn persist_builtin(&mut self, style: wallgen::Style) {
        let config_path = paths::config_file();
        let Ok(text) = std::fs::read_to_string(&config_path) else {
            return;
        };
        let patched = yl_core::toml_patch::set_str(
            &text,
            "wallpaper",
            "generate",
            style.name(),
        );
        // 来源必须跟着改成 builtin，否则下次重载会按 file 去找那张不存在的图。
        let patched = yl_core::toml_patch::set_str(
            &patched,
            "wallpaper",
            "source",
            "builtin",
        );
        if let Err(error) = paths::atomic_write(&config_path, &patched) {
            eprintln!("yld: 写回内置壁纸失败：{error}");
            return;
        }
        self.config.wallpaper.source = yl_core::config::WallSource::Builtin;
        self.config.wallpaper.generate = style.name().to_string();
        self.stamp = config_stamp();
    }

    fn status(&self) -> Status {
        Status {
            version: env!("CARGO_PKG_VERSION").to_string(),
            uptime_secs: self.started.elapsed().as_secs(),
            wallpaper: match (self.wall.current(), self.wall.generated()) {
                (Some(path), _) => path.display().to_string(),
                (None, Some(style)) => format!("generated:{}", style.name()),
                (None, None) => String::new(),
            },
            night_enabled: self.config.night.enabled,
            night_temp: self.config.night.temp,
            clipboard_entries: self.clip.len(),
            bar_backend: backend_name(self.config.bar.backend),
            dark: theme::effective_dark(
                self.config.theme.mode,
                self.wall.luma(),
            ),
        }
    }

    /// 直接从 sysfs 组装电源状态。
    ///
    /// 盖子与外接屏要靠 logind / niri 上报，这里按「盖子打开、无外接屏」处理，
    /// 与 `yl` 在守护未运行时的回退路径完全同源。
    fn power_state(&self) -> PowerState {
        let capabilities = power::sysfs::scan_capabilities();
        let batteries = power::sysfs::scan_batteries();
        let ac_online = power::sysfs::scan_ac_online();
        let snapshot =
            power::sysfs::summarize(&batteries, ac_online, false, false);
        PowerState::assemble(&self.config.power, &capabilities, snapshot)
    }
}

/// 读取 `config.toml`。
fn load_config() -> Result<Config, String> {
    let path = paths::config_file();
    let text = std::fs::read_to_string(&path).map_err(|error| {
        format!(
            "读取 {} 失败：{error}（请先执行 `yl init` 生成默认配置）",
            path.display()
        )
    })?;
    Config::from_toml_str(&text).map_err(|error| error.to_string())
}

fn config_stamp() -> Option<SystemTime> {
    std::fs::metadata(paths::config_file())
        .and_then(|meta| meta.modified())
        .ok()
}

/// 通知各常驻组件重读派生配置。组件没运行时忽略错误。
///
/// 单向发送：`Reload` 没有可用的返回值，等应答只会让这里陪着某个卡住的
/// 组件等满读超时——而它是在守护进程的请求处理路径上跑的，一卡就是所有
/// `yl` 命令一起卡。
fn notify_components() {
    for component in [
        Component::Bar,
        Component::Dock,
        Component::Notify,
        Component::Panel,
        Component::Term,
        Component::Files,
        Component::Settings,
        Component::Monitor,
        Component::Note,
        Component::Pic,
        Component::Music,
        Component::Video,
        Component::Record,
    ] {
        let _ =
            transport::send_component_now(component, &ComponentRequest::Reload);
    }
}

/// 把 Wayland 层的输出信息翻译成对外协议类型。
///
/// `yl-wayland` 目前只上报名称与当前尺寸，拿不到完整模式列表，因此这里只填
/// 当前模式；需要完整模式列表时 `yl display list` 仍可走 niri 兜底。
fn outputs_of(app: &App) -> Vec<OutputInfo> {
    app.outputs()
        .into_iter()
        .map(|output| {
            let mode = Mode::new(output.width, output.height, 0);
            OutputInfo {
                name: output.name,
                make: String::new(),
                model: String::new(),
                serial: None,
                physical_width_mm: 0,
                physical_height_mm: 0,
                modes: vec![mode],
                current_mode: Some(mode),
                scale: output.scale as f64,
                transform: Transform::Normal,
                vrr_supported: false,
                hdr_supported: false,
            }
        })
        .collect()
}

fn backend_name(backend: BarBackend) -> String {
    match backend {
        BarBackend::YlBar => String::from("yl-bar"),
        BarBackend::Waybar => String::from("waybar"),
    }
}

/// 用纳秒时间戳做轮播随机种子：每次换图都不同，也不需要额外依赖。
fn seed_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(0)
}
