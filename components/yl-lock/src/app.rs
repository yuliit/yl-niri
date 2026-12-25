//! 锁屏主循环：建立会话锁、收键盘与指针、把密码交给 PAM 线程。
//!
//! 认证在 PAM 线程里完成，主循环只轮询结果，任何阶段都不阻塞在认证上。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

use yl_core::keymap::{self, NamedKey};
use yl_core::paths;
use yl_core::wallgen::{self, Style};
use yl_core::Rgb;
use yl_lock::clock::{self, Clock};
use yl_lock::flip::FlipClock;
use yl_lock::paint::{self, Scene, View};
use yl_lock::pam;
use yl_lock::prompt::Prompt;
use yl_ui::motion::{caret_lit, caret_remaining, Easing, MotionSpec, Tween};
use yl_ui::paint::FrameUpload;
use yl_ui::{load_bar, text_engine_for, Frame, Material, TextEngine, Tokens};
use yl_wayland::{App, Event, InputEvent, SurfaceId};

/// 动画期间的唤醒间隔：约 60 Hz，软件光栅化在这个节奏下够用。
const TICK_ANIM_MS: u32 = 16;
/// 等帧回调的兜底上限：略大于 60 Hz 的帧间隔，正常情况下回调先到，
/// 只有合成器不回报时才退化成这个节奏的定时刷新。
const FRAME_FALLBACK_MS: u32 = 20;
/// 提交后仍按上屏节拍走的时长：超过这个时间还没等到帧回调，就当合成器
/// 不回报，退回定时刷新，避免一直空转。
const FRAME_PACE_WINDOW: Duration = Duration::from_millis(250);
/// 等认证结果时的唤醒间隔。
const TICK_CHECKING_MS: u32 = 100;
/// 登录层空闲时的唤醒间隔。
const TICK_IDLE_MS: u32 = 60_000;
/// 单次等待的上限。看门狗与信号标志都要靠主循环醒来才能检查，不能睡太久。
const TICK_MAX_MS: u32 = 1_000;
// const WAKE_DISTANCE: f64 = 20.0;
/// 登录阶段按住鼠标往下拖这么远，抽屉就落回去。
const DRAG_BACK_DISTANCE: f64 = 72.0;
/// 会话锁的启动宽限期：超时仍未确认生效就主动放弃，避免锁死会话。
const LOCK_GRACE: Duration = Duration::from_secs(10);
/// PAM 服务名，与登录管理器保持一致，复用同一份 `/etc/pam.d/login` 策略。
const PAM_SERVICE: &str = "login";

/// `wl_keyboard` 修饰位：Shift、CapsLock、NumLock。
const MOD_SHIFT: u32 = 1;
const MOD_CAPS: u32 = 2;
const MOD_NUM: u32 = 16;

/// 收到终止信号后置位；主循环据此先解除锁屏再退出。
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// 诊断日志：只有设置 `YL_LOCK_DEBUG` 才输出，正常使用不打扰日志。
fn trace(message: impl std::fmt::Display) {
    if std::env::var_os("YL_LOCK_DEBUG").is_some() {
        eprintln!("yl-lock: {message}");
    }
}

/// 把 glibc arena 里的空闲页还给内核。
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn trim_heap() {
    // SAFETY: `malloc_trim` 只回收 glibc 空闲页，不触碰任何在用对象。
    unsafe {
        libc::malloc_trim(0);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn trim_heap() {}

/// 交互阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// 只有时钟，任何唤醒输入都会把抽屉抽走。
    Cover,
    /// 抽屉正在抽走 / 已经抽走，密码框可用。
    Login,
    /// 抽屉正在落回：密码框已经收起，动画结束才算回到 Cover。
    Closing,
    /// 认证通过，正在淡出，不再收输入。
    Unlocking,
}

/// 锁屏运行状态。
struct LockApp {
    stage: Stage,
    /// 抽屉上移进度 0→1。
    reveal: Tween,
    /// 解锁淡出 0→1。
    fade: Tween,
    clock: FlipClock,
    prompt: Prompt,
    /// Shift 是否按下，决定字母大小写。
    shift: bool,
    /// CapsLock 是否打开；合成器通过 `Modifiers` 事件给出权威值。
    caps: bool,
    /// NumLock 是否打开：只有打开时小键盘才是数字。
    num_lock: bool,
    auth: Auth,
    /// 唤醒判定的参考点：指针进入锁表面时的位置（指针唤醒停用中）。
    // anchor: Option<(f64, f64)>,
    /// 登录阶段按下鼠标时的位置，用来判定「往下拖」这一手势。
    drag: Option<(f64, f64)>,
    /// 动画参数：时长令牌与开关都从 `[motion]` 派生。
    motion: MotionSpec,
    /// 密码框光标的当前相位：`true` 为亮。
    caret_on: bool,
    /// 光标相位的计时起点。唤醒与「删空密码」时重置，
    /// 保证光标总是在看得见的那一刻从「亮」开始。
    caret_anchor: Instant,
    /// 上一轮推进的时刻，补间的帧间隔从这里算。
    step_anchor: Instant,
    /// 上一轮的帧间隔（毫秒），调试行据此判断掉帧。
    step_ms: f32,
}

impl LockApp {
    fn new(auth: Auth, clock: Clock, motion: MotionSpec) -> Self {
        Self {
            stage: Stage::Cover,
            reveal: Tween::finished(0.0),
            fade: Tween::finished(0.0),
            clock: FlipClock::with_duration(clock, motion.durations().medium2),
            prompt: Prompt::with_duration(
                Prompt::DEFAULT_LIMIT,
                motion.durations().medium4,
            ),
            shift: false,
            caps: false,
            num_lock: true,
            auth,
            // anchor: None,
            drag: None,
            motion,
            caret_on: true,
            caret_anchor: Instant::now(),
            step_anchor: Instant::now(),
            step_ms: 0.0,
        }
    }

    /// 当前阶段，仅单测用来断言交互走到了哪一步。
    #[cfg(test)]
    fn stage(&self) -> Stage {
        self.stage
    }

    /// 抽屉位移进度。
    fn reveal(&self) -> f32 {
        self.reveal.value()
    }

    /// 整屏淡出进度。
    fn fade(&self) -> f32 {
        self.fade.value()
    }

    /// 唤醒：把抽屉抽走，开始收密码。
    fn wake(&mut self) -> bool {
        if self.stage != Stage::Cover {
            return false;
        }
        trace("唤醒锁屏，抽屉抽走");
        self.stage = Stage::Login;
        self.restart_caret();
        self.reveal = self.motion.tween(
            0.0,
            1.0,
            self.motion.durations().long2,
            Easing::Emphasized,
        );
        true
    }

    /// 回到时钟锁屏：抽屉从上方落回来，输入与提示一并清掉。
    fn sleep(&mut self) -> bool {
        if self.stage != Stage::Login {
            return false;
        }
        trace("收起抽屉，回到时钟锁屏");
        self.stage = Stage::Closing;
        self.reveal = self.motion.tween(
            1.0,
            0.0,
            self.motion.durations().long2,
            Easing::Emphasized,
        );
        self.prompt.reset();
        self.drag = None;
        // 参考点作废：抽屉落回之后，指针再动 20px 才会重新唤醒，
        // 否则刚收起来就又被同一次移动弹回去。
        // self.anchor = None;
        true
    }

    /// 处理一个按键，返回是否需要重绘。
    /// Cover 阶段的任何按键只用来唤醒，不会进入密码框——否则「按一下键唤醒」
    fn on_key(&mut self, code: u32, pressed: bool) -> bool {
        if self.stage == Stage::Cover {
            return pressed && self.wake();
        }
        if self.stage != Stage::Login {
            // 落回动画与解锁淡出期间一律不收输入：前者是「已经在走了」，
            // 后者是「已经认证通过」，再改状态只会把画面卡在半路。
            return false;
        }
        // Shift 的按下与抬起都要跟踪，否则大写字母会一直错
        if keymap::is_shift(code) {
            self.shift = pressed;
            return false;
        }
        if keymap::is_caps_lock(code) {
            if pressed {
                self.caps = !self.caps;
                trace(format!("capslock 本地翻转为 {}", self.caps));
            }
            return false;
        }
        if !pressed {
            return false;
        }
        // Esc 是「退回去」：抽屉落回，重新只剩时钟。
        if keymap::named(code) == Some(NamedKey::Escape) {
            return self.sleep();
        }
        if let Some(ch) = keymap::text_with_caps(code, self.shift, self.caps) {
            return self.prompt.push(ch);
        }
        if self.num_lock {
            if let Some(ch) = keymap::numpad_text(code) {
                return self.prompt.push(ch);
            }
        }
        match keymap::named(code) {
            Some(NamedKey::Backspace) => {
                let changed = self.prompt.backspace();
                // 删空之后光标要立刻出现：相位若从旧的计时点继续算，
                // 可能正好落在「灭」的半周期里，看起来像光标丢了。
                if changed && self.prompt.is_empty() {
                    self.restart_caret();
                }
                changed
            }
            Some(NamedKey::Enter) => self.submit(),
            _ => false,
        }
    }

    /// 同步合成器给出的修饰键状态。
    fn on_modifiers(&mut self, depressed: u32, locked: u32) {
        self.shift = depressed & MOD_SHIFT != 0;
        let caps = locked & MOD_CAPS != 0;
        if caps != self.caps {
            self.caps = caps;
            trace(format!("capslock 同步为 {caps}"));
        }
        let num_lock = locked & MOD_NUM != 0;
        if num_lock != self.num_lock {
            self.num_lock = num_lock;
            trace(format!("numlock 同步为 {num_lock}"));
        }
    }

    /// 指针进入锁表面：唤醒停用期间保留空实现，事件循环不必为此分支。
    fn on_pointer_enter(&mut self, _x: f64, _y: f64) -> bool {
        // self.anchor = Some((x, y));
        false
    }

    /// 指针移动：登录阶段往下拖则落回抽屉。
    fn on_pointer_motion(&mut self, _x: f64, y: f64) -> bool {
        if self.stage == Stage::Login {
            if let Some((_, ay)) = self.drag {
                if y - ay > DRAG_BACK_DISTANCE {
                    return self.sleep();
                }
            }
            return false;
        }
        // if self.stage != Stage::Cover {
        //     return false;
        // }
        // let Some((ax, ay)) = self.anchor else {
        //     self.anchor = Some((x, y));
        //     return false;
        // };
        // if (x - ax).hypot(y - ay) > WAKE_DISTANCE {
        //     self.wake()
        // } else {
        //     false
        // }
        false
    }

    /// 指针按下：点击即唤醒；登录阶段按下则是「往下拖」手势的起点。
    fn on_pointer_button(&mut self, pressed: bool, x: f64, y: f64) -> bool {
        match self.stage {
            Stage::Cover => pressed && self.wake(),
            Stage::Login => {
                self.drag = if pressed { Some((x, y)) } else { None };
                false
            }
            _ => false,
        }
    }

    /// 提交密码。空输入、验证中的重复回车、未唤醒时都被忽略。
    fn submit(&mut self) -> bool {
        if self.stage != Stage::Login {
            return false;
        }
        let Some(password) = self.prompt.take() else {
            return false;
        };
        trace(format!("提交密码（{} 字符）", password.chars().count()));
        if self.auth.send(password).is_err() {
            self.prompt.fail("认证服务不可用");
        }
        true
    }

    /// 取回认证结果，返回 `true` 表示开始淡出。
    fn poll_auth(&mut self) -> bool {
        let mut unlock = false;
        loop {
            match self.auth.result.try_recv() {
                Ok(Ok(())) => {
                    trace("PAM 认证通过");
                    unlock = true;
                }
                Ok(Err(message)) => {
                    trace(format!("PAM 认证失败：{message}"));
                    // 抽屉已经落回（或正在落回）时没有密码框可提示，
                    // 记到已经收起来的框上只会让下次唤醒时凭空冒出红字。
                    if self.stage == Stage::Login {
                        self.prompt.fail(message);
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    // 认证线程意外退出时必须把界面从「验证中」拉回来：
                    // 否则锁屏会永远吞掉新按键，用户再也输不进密码。
                    trace("认证线程已退出");
                    if self.stage == Stage::Login {
                        self.prompt.fail("认证服务不可用");
                    }
                    break;
                }
            }
        }
        if unlock && self.stage == Stage::Login {
            self.stage = Stage::Unlocking;
            self.fade = self.motion.tween(
                0.0,
                1.0,
                self.motion.durations().medium2,
                Easing::EmphasizedDecelerate,
            );
            return true;
        }
        false
    }

    /// 时间走字，返回是否变了（变了就要重烘抽屉层）。
    ///
    /// `now` 是翻转的起点：等整秒的那段时间不能算进新翻转，否则第一帧就
    /// 吃掉好几帧的进度，看起来忽快忽慢。
    fn set_clock(&mut self, time: Clock, now: Instant) -> bool {
        if *self.clock.time() == time {
            return false;
        }
        if self.covered() {
            self.clock.set_time(time, now);
        } else {
            self.clock.jump_to(time);
        }
        true
    }

    /// 抽屉是否还遮着屏幕：Cover 阶段全遮，抽走过程中仍遮住一部分。
    fn covered(&self) -> bool {
        self.stage == Stage::Cover || !self.reveal.done()
    }

    /// 推进所有动画，返回这一帧是否需要重绘。
    ///
    /// 补间按 `now` 与上一轮的间隔推进，翻页按 `now` 与翻转起点的距离取值：
    /// 帧率只决定采样密度，一轮被拖长也不会让动画跟着变慢。
    fn advance(&mut self, now: Instant) -> bool {
        let was = self.is_animating();
        let reveal_was_moving = !self.reveal.done();
        // 亚毫秒精度：`as_millis` 会把不到 1ms 的一轮截断成 0，补间于是永远
        // 走不动，而「走不动」又让画面不再变脏、循环跑得更快 —— 一旦踩进
        // 这个自锁，翻页时钟就会一直空转吃满一个核。
        let dt_ms = now
            .saturating_duration_since(self.step_anchor)
            .as_secs_f32()
            * 1000.0;
        self.step_anchor = now;
        self.step_ms = dt_ms;
        // 抽屉一旦开始动就让它动到底：认证恰好在动画中途通过时也不能停在
        // 半路，否则淡出的会是「抽屉卡在半空」的画面。
        if self.stage != Stage::Cover {
            self.reveal.advance(dt_ms);
        }
        // 抽屉落定（抽走或落回）的那一帧，把动画期间攒下的临时缓冲还给内核。
        if reveal_was_moving && self.reveal.done() {
            trim_heap();
        }
        // 落到底才真正回到 Cover：提前切阶段会让秒变的时钟更新按「看得见」
        // 处理，从而在一张已经盖满屏幕的抽屉上起翻页。
        if self.stage == Stage::Closing && self.reveal.done() {
            self.stage = Stage::Cover;
        }
        if self.stage == Stage::Unlocking {
            self.fade.advance(dt_ms);
        }
        if self.prompt.is_shaking() {
            self.prompt.advance(dt_ms);
        }
        // 抽屉还在屏幕上就得继续推翻页：唤醒正好撞上一次翻转时，
        // 数字会停在半折状态跟着抽屉一起往上走。
        if self.covered() {
            self.clock.advance(now);
        }
        was
    }

    fn is_animating(&self) -> bool {
        let reveal = self.stage != Stage::Cover && !self.reveal.done();
        let fade = self.stage == Stage::Unlocking && !self.fade.done();
        let shake = self.prompt.is_shaking();
        let flip = self.covered() && self.clock.is_animating();
        reveal || fade || shake || flip
    }

    /// 淡出是否已经完成，可以交还会话了。
    fn fade_done(&self) -> bool {
        self.stage == Stage::Unlocking && self.fade.done()
    }

    /// 密码框此刻是否该显示光标。
    fn caret_active(&self) -> bool {
        self.stage == Stage::Login
            && self.prompt.is_empty()
            && !self.prompt.is_checking()
    }

    /// 光标相位从「亮」重新开始计时。
    fn restart_caret(&mut self) {
        self.caret_anchor = Instant::now();
        self.caret_on = true;
    }

    /// 按时间翻转光标相位，返回是否需要重绘。
    fn sync_caret(&mut self, now: Instant) -> bool {
        let lit = caret_lit(now.duration_since(self.caret_anchor).as_millis());
        if self.caret_on == lit {
            return false;
        }
        self.caret_on = lit;
        true
    }

    /// 距离光标下一次翻转还有多少毫秒。
    fn caret_remaining(&self, now: Instant) -> u32 {
        caret_remaining(now.duration_since(self.caret_anchor).as_millis())
    }

    /// 下一次等待多久。
    fn timeout_ms(&self, within_ms: u32, now: Instant) -> u32 {
        if self.is_animating() {
            TICK_ANIM_MS
        } else if self.prompt.is_checking() {
            TICK_CHECKING_MS
        } else if self.stage == Stage::Cover {
            clock::millis_until_next_second(within_ms)
        } else if self.caret_active() {
            self.caret_remaining(now)
        } else {
            TICK_IDLE_MS
        }
    }
}

/// 认证线程句柄。
struct Auth {
    tx: Sender<String>,
    result: Receiver<Result<(), String>>,
}

impl Auth {
    fn spawn(user: String) -> Self {
        let (tx, task) = channel::<String>();
        let (done, result) = channel::<Result<(), String>>();
        std::thread::spawn(move || {
            while let Ok(password) = task.recv() {
                let outcome = pam::authenticate(PAM_SERVICE, &user, &password);
                wipe(password);
                if done.send(outcome).is_err() {
                    break;
                }
            }
        });
        Self { tx, result }
    }

    fn send(&self, password: String) -> Result<(), ()> {
        self.tx.send(password).map_err(|_| ())
    }
}

/// 尽力抹掉密码的明文副本。
///
/// 这是「减少驻留时间」而非「保证不可恢复」：分配器可能已在别处留下副本，
/// 不能把它当成安全保证。
fn wipe(mut text: String) {
    // SAFETY: `as_mut_vec` 只在本函数内使用，写回的都是合法字节（清零），
    // 随后立刻 `clear`，字符串仍然保持 UTF-8 合法（空串）。
    unsafe {
        let bytes = text.as_mut_vec();
        for byte in bytes.iter_mut() {
            *byte = 0;
        }
        bytes.clear();
    }
}

/// 壁纸来源：必须与桌面正在显示的那张完全一致。
/// 锁屏客户端看不到合成器里的桌面内容，只能按同一套参数重新生成（内置风格）
enum WallSource {
    Generated { style: Style, seed: u64, base: Rgb },
    File(yl_core::png::Image),
}

/// 读 `config.toml`；缺失或损坏时退回默认配置。
fn load_config() -> yl_core::Config {
    std::fs::read_to_string(paths::config_file())
        .ok()
        .and_then(|text| yl_core::Config::from_toml_str(&text).ok())
        .unwrap_or_default()
}

impl WallSource {
    /// 按 `config.toml` 复现桌面壁纸：优先图片文件，缺失则回退内置风格。
    fn from_config(config: &yl_core::Config) -> Self {
        if config.wallpaper.uses_file() {
            let path = paths::expand_tilde(&config.wallpaper.path);
            match std::fs::read(&path).map_err(|error| error.to_string()) {
                Ok(bytes) => match yl_core::png::decode(&bytes) {
                    Ok(image) => {
                        trace(format!("锁屏壁纸取自 {}", path.display()));
                        return Self::File(image);
                    }
                    Err(error) => trace(format!(
                        "锁屏壁纸解码失败（{error}），改用内置风格"
                    )),
                },
                Err(error) => {
                    trace(format!("锁屏壁纸读取失败（{error}），改用内置风格"))
                }
            }
        }
        let base = yl_core::preset::wallpaper_base(config);
        Self::Generated {
            style: config.wallpaper.generate_style().unwrap_or_default(),
            seed: wallgen::DEFAULT_SEED,
            base,
        }
    }

    fn scene(&self, width: u32, height: u32) -> Scene {
        match self {
            Self::Generated { style, seed, base } => {
                Scene::new(width, height, *style, *seed, *base)
            }
            Self::File(image) => {
                let width = width.max(1);
                let height = height.max(1);
                // cover 给的是预乘 ARGB8888（可直接提交给 wl_shm 的字节序），
                // 不是 RGBA，Scene 那边按这个顺序读。
                let pixels = yl_core::raster::cover(image, width, height);
                Scene::from_cover(width, height, &pixels)
            }
        }
    }
}

/// 一个输出上的锁表面：帧缓冲 + 它自己那份壁纸与抽屉层。
struct Surface {
    frame: Frame,
    scene: Scene,
    /// 逐行增量上传：只常驻每行一个指纹，像素直接写进共享内存那一格的映射。
    upload: FrameUpload,
}

/// 安装信号处理器：锁屏被外部终止时先解除锁再退出。
fn install_signal_handlers() {
    extern "C" fn on_signal(_signal: libc::c_int) {
        INTERRUPTED.store(true, Ordering::SeqCst);
    }
    // SAFETY: 处理器只写一个原子量，是异步信号安全的；`signal` 是 libc 提供的
    // 标准接口，失败时也只是拿不到「优雅解锁」，不影响正常解锁流程。
    unsafe {
        let handler = on_signal as *const () as libc::sighandler_t;
        libc::signal(libc::SIGINT, handler);
        libc::signal(libc::SIGTERM, handler);
        libc::signal(libc::SIGHUP, handler);
    }
}

/// 结束锁屏：先销毁锁对象再决定返回值。
///
/// 所有退出路径都必须经过这里——无论成功、失败还是收到信号，锁对象都要在进程退出前释放。
fn finish(
    app: &mut App,
    outcome: Result<(), String>,
    reason: &str,
) -> Result<(), String> {
    trace(format!("结束锁屏（{reason}）"));
    app.unlock_session();
    let _ = app.pump(0);
    outcome
}

/// 进入锁屏并阻塞到解锁成功。
pub fn run() -> Result<(), String> {
    install_signal_handlers();

    let bar = load_bar();
    // 壁纸与动画参数同读一份配置：分成两次读，改配置后可能拿到两个版本。
    let config = load_config();
    // 锁屏卡片与密码框也跟着全局材质走，透出底下的壁纸。
    let material = Material::from_config(&config);
    let tokens = Tokens::from_bar(&bar.colors).with_material(&material);
    let mut app = App::connect().map_err(|error| error.to_string())?;

    let user = pam::current_user();
    trace(format!("锁屏启动，用户 {user}，PAM 服务 {PAM_SERVICE}"));
    let source = WallSource::from_config(&config);
    let motion = MotionSpec::from_config(&config.motion);
    let (now, _) = local_now();
    let mut state = LockApp::new(Auth::spawn(user.clone()), now, motion);
    let ids = app.lock_session().map_err(|error| error.to_string())?;
    trace(format!("锁表面：{ids:?}"));

    let requested = Instant::now();
    let mut confirmed: Option<Instant> = None;
    let mut configured: Option<Instant> = None;
    let mut surfaces: HashMap<SurfaceId, Surface> = HashMap::new();
    let mut engine: Option<TextEngine> = Some(text_engine_for(&bar.font));
    let mut dirty = true;
    // 上一次画出来的日期：只有跨天时才需要重烘抽屉层。
    let mut shown_date: Option<String> = None;

    let mut dbg_kinds: std::collections::HashMap<String, u32> =
        std::collections::HashMap::new();
    let mut dbg_cause = 0u32;
    let mut dbg_loops = 0u32;
    let mut dbg_frames = 0u32;
    let mut dbg_stat = Instant::now();
    // 上一次提交帧的时刻：等上屏的节拍只在提交后的一小段时间内生效。
    let mut committed_at: Option<Instant> = None;
    loop {
        dbg_loops += 1;
        if INTERRUPTED.load(Ordering::SeqCst) {
            return finish(&mut app, Ok(()), "收到终止信号");
        }
        // 看门狗：锁对象建好了却迟迟不生效 / 生效了却一个表面都没配置出来，
        // 用户看到的即一块黑屏且无法操作——宁愿放弃锁定，也不能锁死会话。
        if (confirmed.is_none() || configured.is_none())
            && requested.elapsed() >= LOCK_GRACE
        {
            let missing = if confirmed.is_none() {
                "合成器未确认锁定"
            } else {
                "没有任何输出完成配置"
            };
            return finish(
                &mut app,
                Err(format!(
                    "会话锁 {} 秒内未生效（{missing}），已主动放弃以免锁死会话",
                    LOCK_GRACE.as_secs()
                )),
                "看门狗超时",
            );
        }

        // 唤醒时刻按「现在」重算：上一轮采样到本轮绘制之间还有一段绘制
        // 耗时，用上一轮采到的秒内偏移算，整秒的唤醒会一轮比一轮晚。
        let wait_now = Instant::now();
        let (_, within) = local_now();
        let mut timeout = state.timeout_ms(within, wait_now).min(TICK_MAX_MS);
        // 有活要干、而上一帧还没上屏：等合成器回报再画，节拍由刷新率决定。
        // 连续提交会堆积成「跳过中间帧」，翻页看起来就是卡住之后跳一格。
        // 回调迟迟不来（合成器不回报帧事件）就退回定时刷新，免得空转。
        let pacing = (dirty || state.is_animating())
            && !surfaces.is_empty()
            && committed_at.is_some_and(|at| {
                wait_now.saturating_duration_since(at) < FRAME_PACE_WINDOW
            });
        if pacing {
            let ready = surfaces.keys().all(|id| !app.awaiting_frame(*id));
            timeout = match ready {
                true => 0,
                false => FRAME_FALLBACK_MS,
            };
        }
        let dbg_timeout = timeout;
        let events = match app.pump(timeout) {
            Ok(events) => events,
            Err(error) => {
                trace(format!("Wayland 事件循环出错：{error}"));
                return finish(
                    &mut app,
                    Err(error.to_string()),
                    "事件循环出错",
                );
            }
        };

        if std::env::var_os("YL_LOCK_DEBUG").is_some() {
            for event in &events {
                let full = format!("{event:?}");
                let key = if full.starts_with("Input") {
                    full.split("event: ")
                        .nth(1)
                        .unwrap_or("?")
                        .split(['{', '}'])
                        .next()
                        .unwrap_or("?")
                        .to_string()
                } else {
                    full.split(['{', '(']).next().unwrap_or("?").to_string()
                };
                *dbg_kinds.entry(key).or_insert(0u32) += 1;
            }
        }
        for event in &events {
            match event {
                Event::Configured { id, width, height } => {
                    trace(format!("表面 {id} 配置为 {width}×{height}"));
                    configured.get_or_insert_with(Instant::now);
                    let old = surfaces.remove(id);
                    let (old_frame, old_scene) = match old {
                        Some(entry) => (Some(entry.frame), Some(entry.scene)),
                        None => (None, None),
                    };
                    let frame = yl_ui::reuse_frame(
                        old_frame,
                        *width,
                        *height,
                        tokens,
                        || {
                            engine
                                .take()
                                .unwrap_or_else(|| text_engine_for(&bar.font))
                        },
                    );
                    // 尺寸没变就留着旧壁纸：重新生成一张 4K 壁纸要几十毫秒
                    let scene = match old_scene {
                        Some(scene) if !scene.resized(*width, *height) => scene,
                        _ => source.scene(*width, *height),
                    };
                    dbg_cause |= 1;
                    surfaces.insert(
                        *id,
                        Surface {
                            frame,
                            scene,
                            upload: FrameUpload::new(),
                        },
                    );
                    dirty = true;
                }
                Event::Closed { id } => {
                    if let Some(entry) = surfaces.remove(id) {
                        engine = Some(entry.frame.text);
                    }
                    dirty = true;
                    dbg_cause |= 2;
                }
                Event::Locked => {
                    trace("会话已锁定");
                    confirmed.get_or_insert_with(Instant::now);
                }
                Event::OutputsChanged => {
                    // 锁期间新接入的屏也必须立刻盖住，否则会露出桌面
                    if let Err(error) = app.ensure_lock_surfaces() {
                        return finish(
                            &mut app,
                            Err(error.to_string()),
                            "补齐锁表面失败",
                        );
                    }
                }
                Event::Input { id, event } if surfaces.contains_key(id) => {
                    dbg_cause |= 4;
                    dirty |= match event {
                        InputEvent::Key { code, pressed } => {
                            state.on_key(*code, *pressed)
                        }
                        InputEvent::Modifiers {
                            depressed, locked, ..
                        } => {
                            state.on_modifiers(*depressed, *locked);
                            false
                        }
                        InputEvent::PointerEnter { x, y } => {
                            state.on_pointer_enter(*x, *y)
                        }
                        InputEvent::PointerMotion { x, y } => {
                            state.on_pointer_motion(*x, *y)
                        }
                        InputEvent::PointerButton { pressed, x, y, .. } => {
                            state.on_pointer_button(*pressed, *x, *y)
                        }
                        _ => false,
                    };
                }
                Event::Input { id, event } => {
                    // 走到这里说明输入确实到了客户端，但对应表面还没配置好：
                    // 这是「输密码没反应」排查中最关键的一条线索。
                    trace(format!("表面 {id} 尚未就绪，忽略 {event:?}"));
                }
                Event::LockFinished => {
                    // 合成器要求结束锁：按协议销毁锁对象再退出
                    return finish(&mut app, Ok(()), "合成器结束会话锁");
                }
                _ => {}
            }
        }

        if state.poll_auth() {
            dirty = true;
            dbg_cause |= 8;
        }

        // 一轮一个时刻：时间更新、翻页、光标相位都以它为基准，免得同一轮
        // 里翻页的起点和推进的时刻各取各的。
        let now = Instant::now();
        let (time, _) = local_now();
        if state.set_clock(time, now) {
            // 秒变了就要重画一帧；具体哪几位数字翻页由场景自己按脏区判断，
            // 不必整块重烘 —— 每秒重烘整屏正是之前卡顿的来源。
            //
            // 抽屉已经抽走时时钟根本不在屏幕上，这时重画只会空重铺一遍
            // 登录层（整屏 13MB 拷贝 + 26MB 共享内存写入），一秒一次没有意义。
            if state.covered() {
                dirty = true;
                dbg_cause |= 16;
            }
            // 日期只在跨天时变，那时也只需原地补画日期那一行，抽屉层不必重烘。
            let date = state.clock.time().date_text();
            if shown_date.as_deref() != Some(date.as_str()) {
                shown_date = Some(date);
                for surface in surfaces.values_mut() {
                    surface.scene.invalidate_date();
                }
            }
        }

        if state.advance(now) {
            dirty = true;
            dbg_cause |= 32;
        }
        if state.sync_caret(now) {
            dirty = true;
            dbg_cause |= 64;
        }

        let mut committed = false;
        if dirty {
            let view = View {
                clock: &state.clock,
                prompt: &state.prompt,
                user: &user,
                reveal: state.reveal(),
                fade: state.fade(),
                caret_on: state.caret_on,
            };
            // 还有表面在等上一帧上屏、这一轮没画成：脏标记要留着。
            let mut pending = false;
            for (id, surface) in surfaces.iter_mut() {
                // 上一帧还没上屏就先让位：对每条输入事件都提交新帧，buffer
                // 交换会排起队来，合成器只显示最后一帧，翻页就丢中间帧。
                if !app.ready_to_draw(Some(*id)) {
                    pending = true;
                    continue;
                }
                let Surface {
                    frame,
                    scene,
                    upload,
                } = surface;
                // 抽屉盖满屏幕时屏幕上即抽屉层本身，绘制会直接把画布
                // 释放掉、让上传直接从 `scene.cover` 取像素；只有抽屉被
                // 抽走时合成结果才在画布上。两条路径的像素内容一一对应，
                // 行指纹比对能自动找出差异，切换来源不会漏掉任何变化。
                let composited = paint::draw(frame, &bar, scene, &view);
                let source = if composited {
                    &frame.canvas
                } else {
                    scene.cover()
                };
                let (width, height) =
                    (frame.canvas.width(), frame.canvas.height());
                // 整屏都没动（静止的锁屏即这样）：不必提交，合成器那边
                // 什么都不会发生，进程可以立刻回到事件阻塞。只把变化的行转
                // 成预乘像素，直接写进共享内存那一格，不再有整帧镜像。
                let Some(area) = upload.dirty(source) else {
                    continue;
                };
                let damage = (
                    area.x as i32,
                    area.y as i32,
                    area.w as i32,
                    area.h as i32,
                );
                if let Err(error) = app.commit_frame_direct(
                    *id,
                    width,
                    height,
                    damage,
                    |dst, stride, full| {
                        upload.paint(source, dst, stride, area, full);
                    },
                ) {
                    trace(format!("提交帧失败：{error}"));
                    return finish(
                        &mut app,
                        Err(error.to_string()),
                        "提交帧失败",
                    );
                }
                committed = true;
            }
            // 有表面在等上屏时保留脏标记：这一轮没画成，下一轮接着画。
            dirty = pending;
            if committed {
                committed_at = Some(now);
            }
            dbg_frames += 1;
        }
        if std::env::var_os("YL_LOCK_DEBUG").is_some()
            && dbg_stat.elapsed().as_millis() >= 1_000
        {
            eprintln!(
                "yl-lock: 1 秒内 {dbg_loops} 轮循环、{dbg_frames} 帧，最后一次 timeout={dbg_timeout}ms，原因 {dbg_cause:?}，dt={} reveal={} covered={} anim={} 翻页 {:?} 事件 {dbg_kinds:?}",
                state.step_ms,
                state.reveal.value(),
                state.covered(),
                state.is_animating(),
                state.clock.debug_progress()
            );
            dbg_kinds.clear();
            dbg_cause = 0;
            dbg_loops = 0;
            dbg_frames = 0;
            dbg_stat = Instant::now();
        }

        // 没有事件、也没有真的画出像素，说明这一轮是 `poll` 被无意义地
        // 叫醒（合成器那边没有任何数据可读）。不睡这一下就会原地空转，
        // 一秒钟几千轮、空吃掉一整个核。等上屏的那一轮例外：下一轮会阻塞
        // 在帧回调上，多睡这一下只会白等。
        if events.is_empty() && !committed && !pacing {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }

        // 淡出画完最后一帧才交还会话：否则桌面会在半黑状态下露出来。
        if state.fade_done() {
            return finish(&mut app, Ok(()), "认证通过");
        }
    }
}

/// 本地时区下的当前时间，外加「当前秒内已走了多少毫秒」。
fn local_now() -> (Clock, u32) {
    let mut ts: libc::timespec = unsafe { std::mem::zeroed() };
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: `clock_gettime` 与 `localtime_r` 都只写我们提供的结构体。
    unsafe {
        libc::clock_gettime(libc::CLOCK_REALTIME, &mut ts);
        libc::localtime_r(&ts.tv_sec, &mut tm);
    }
    let within = (ts.tv_nsec / 1_000_000) as u32;
    (Clock::from_epoch_seconds(ts.tv_sec + tm.tm_gmtoff), within)
}

#[cfg(test)]
mod tests {
    use super::*;
    use yl_lock::prompt::Status;
    use yl_ui::motion::CARET_BLINK_MS;

    /// 测试用的墙钟：`advance` 按两次调用之间的间隔推进补间，测试得自己拨表。
    struct Wall(Instant);

    impl Wall {
        fn new() -> Self {
            Self(Instant::now())
        }

        fn now(&self) -> Instant {
            self.0
        }

        /// 把表拨 `ms` 毫秒，再推进一轮。
        fn step(&mut self, app: &mut LockApp, ms: f32) -> bool {
            self.0 += Duration::from_secs_f32(ms / 1000.0);
            app.advance(self.0)
        }
    }

    /// 造一个不启动认证线程的 `LockApp`：结果通道的发送端当场丢弃，
    /// 等价于「认证线程已经没了」。
    fn idle_app() -> (LockApp, Receiver<String>) {
        let (task, task_rx) = channel::<String>();
        let (done, result) = channel::<Result<(), String>>();
        drop(done);
        (
            LockApp::new(
                Auth { tx: task, result },
                Clock::from_epoch_seconds(0),
                MotionSpec::from_config(&yl_core::config::Motion::default()),
            ),
            task_rx,
        )
    }

    /// 已经唤醒到登录阶段的 `LockApp`。
    fn login_app() -> (LockApp, Receiver<String>) {
        let (mut app, task) = idle_app();
        assert!(app.wake());
        (app, task)
    }

    #[test]
    fn cover_starts_without_prompt() {
        let (app, _task) = idle_app();
        assert_eq!(app.stage(), Stage::Cover);
        assert_eq!(app.reveal(), 0.0, "锁定时抽屉必须完全盖住登录层");
        assert!(app.prompt.is_empty());
    }

    #[test]
    fn any_key_wakes_and_is_not_typed() {
        let (mut app, _task) = idle_app();
        assert!(app.on_key(30, true), "按字母键必须唤醒");
        assert_eq!(app.stage(), Stage::Login);
        assert!(app.prompt.is_empty(), "唤醒用的那次按键不能进密码框");
        // 唤醒之后的按键才进密码框
        assert!(app.on_key(30, true));
        assert_eq!(app.prompt.len(), 1);
    }

    #[test]
    fn key_release_does_not_wake() {
        let (mut app, _task) = idle_app();
        assert!(!app.on_key(30, false));
        assert_eq!(app.stage(), Stage::Cover);
    }

    #[test]
    fn pointer_click_wakes() {
        let (mut app, _task) = idle_app();
        assert!(app.on_pointer_button(true, 100.0, 100.0));
        assert_eq!(app.stage(), Stage::Login);
    }

    // 指针唤醒停用：以下用例连同实现一起注释，恢复时一并放开。
    // #[test]
    // fn small_pointer_movement_does_not_wake() {
    //     let (mut app, _task) = idle_app();
    //     app.on_pointer_enter(100.0, 100.0);
    //     assert!(!app.on_pointer_motion(110.0, 110.0), "14px 不该唤醒");
    //     assert!(!app.on_pointer_motion(118.0, 100.0), "18px 不该唤醒");
    //     assert_eq!(app.stage(), Stage::Cover);
    //     assert!(app.on_pointer_motion(125.0, 100.0), "25px 必须唤醒");
    //     assert_eq!(app.stage(), Stage::Login);
    // }

    /// 抽屉落回之后，指针再动一次只该重新定参考点：
    /// 否则「刚收起来」就被上一次的位移又弹回登录层。
    // #[test]
    // fn closing_resets_wake_anchor() {
    //     let (mut app, _task) = login_app();
    //     app.advance(1000.0);
    //     assert!(app.on_key(1, true), "Esc 必须收起抽屉");
    //     assert_eq!(app.stage(), Stage::Closing);
    //     assert!(app.advance(1000.0));
    //     assert_eq!(app.stage(), Stage::Cover);
    //     assert!(!app.on_pointer_motion(10.0, 10.0), "先定参考点");
    //     assert_eq!(app.stage(), Stage::Cover);
    //     assert!(app.on_pointer_motion(10.0, 40.0));
    //     assert_eq!(app.stage(), Stage::Login);
    // }

    #[test]
    fn motion_in_cover_never_wakes() {
        let (mut app, _task) = idle_app();
        app.on_pointer_enter(100.0, 100.0);
        assert!(!app.on_pointer_motion(110.0, 110.0));
        assert!(!app.on_pointer_motion(400.0, 400.0), "移动不再唤醒锁屏");
        assert_eq!(app.stage(), Stage::Cover);
    }

    #[test]
    fn escape_returns_to_clock_and_clears_prompt() {
        let (mut app, _task) = login_app();
        let mut wall = Wall::new();
        wall.step(&mut app, 1000.0);
        app.on_key(30, true);
        app.prompt.push('x');
        assert_eq!(app.prompt.len(), 2);
        assert!(app.on_key(1, true), "Esc 必须收起抽屉");
        assert_eq!(app.stage(), Stage::Closing);
        assert!(app.prompt.is_empty(), "收起时密码必须清空");
        assert!(matches!(app.prompt.status(), Status::Idle));
        // 落回过程中不再收输入，抽屉一路落到底才回到 Cover
        assert!(!app.on_key(30, true));
        assert!(wall.step(&mut app, 1000.0));
        assert_eq!(app.reveal(), 0.0);
        assert_eq!(app.stage(), Stage::Cover);
        assert!(!app.is_animating(), "落到底必须停帧");
        assert!(app.prompt.is_empty());
    }

    #[test]
    fn dragging_down_returns_to_clock() {
        let (mut app, _task) = login_app();
        let mut wall = Wall::new();
        wall.step(&mut app, 1000.0);
        assert!(!app.on_pointer_button(true, 400.0, 300.0));
        assert!(!app.on_pointer_motion(400.0, 340.0), "拖 40px 还不够");
        assert!(app.on_pointer_motion(400.0, 380.0), "拖 80px 必须收起");
        assert_eq!(app.stage(), Stage::Closing);
        assert!(!app.on_pointer_button(false, 400.0, 380.0));
        assert!(wall.step(&mut app, 1000.0));
        assert_eq!(app.stage(), Stage::Cover);
    }

    /// 唤醒之后往上拖不该把抽屉收回去：手势是单向的。
    #[test]
    fn dragging_up_keeps_the_drawer_open() {
        let (mut app, _task) = login_app();
        let mut wall = Wall::new();
        wall.step(&mut app, 1000.0);
        app.on_pointer_button(true, 400.0, 500.0);
        assert!(!app.on_pointer_motion(400.0, 380.0));
        assert_eq!(app.stage(), Stage::Login);
    }

    // 指针唤醒停用，这条用例随实现一起注释。
    // #[test]
    // fn motion_without_anchor_only_records_it() {
    //     let (mut app, _task) = idle_app();
    //     assert!(!app.on_pointer_motion(500.0, 500.0));
    //     assert_eq!(app.stage(), Stage::Cover);
    //     assert!(!app.on_pointer_motion(510.0, 500.0), "10px 还不够");
    //     assert!(app.on_pointer_motion(525.0, 500.0), "距参考点 25px 才唤醒");
    // }

    #[test]
    fn reveal_animation_settles() {
        let (mut app, _task) = login_app();
        let mut wall = Wall::new();
        assert!(app.is_animating());
        assert!(wall.step(&mut app, 100.0));
        assert!(app.reveal() > 0.0 && app.reveal() < 1.0);
        assert!(wall.step(&mut app, 600.0));
        assert_eq!(app.reveal(), 1.0);
        assert!(!app.is_animating(), "抽屉到位后必须停帧");
    }

    /// 抽屉抽走之后按秒更新只该「跳」到新时间：时钟已经不在屏幕上，
    /// 这时候起的翻页永远等不到推进，数字会停在折了一半的状态。
    #[test]
    fn clock_updates_without_drawer_leave_no_half_flips() {
        let (mut app, _task) = login_app();
        let mut wall = Wall::new();
        assert!(wall.step(&mut app, 1000.0));
        assert_eq!(app.reveal(), 1.0);
        let mut time = *app.clock.time();
        for second in 1..4 {
            time.second = second;
            assert!(app.set_clock(time, wall.now()));
            assert!(
                app.clock.debug_progress().iter().all(Option::is_none),
                "抽屉不在屏幕上时不该起翻页"
            );
        }
    }

    /// 真实循环里一轮可能远不到 1ms：补间必须按亚毫秒推进。
    #[test]
    fn flip_settles_with_sub_millisecond_ticks() {
        let (mut app, _task) = idle_app();
        let mut wall = Wall::new();
        let mut time = *app.clock.time();
        for second in 1..5 {
            time.second = second;
            assert!(app.set_clock(time, wall.now()));
            // 0.2ms 一轮、共 1000ms，翻页必须在这段里收敛
            for _ in 0..5_000 {
                wall.step(&mut app, 0.2);
            }
            assert!(!app.is_animating(), "第 {second} 秒的翻页没有收敛");
            assert!(app.clock.debug_progress().iter().all(Option::is_none));
        }
    }

    #[test]
    fn caps_lock_toggles_and_follows_compositor() {
        let (mut app, _task) = login_app();
        assert!(!app.caps);
        app.on_key(58, true);
        assert!(app.caps);
        app.on_key(58, false);
        assert!(app.caps);
        // 合成器说 CapsLock 已关：本地状态必须跟着关，否则字母会一直反着来
        app.on_modifiers(0, 0);
        assert!(!app.caps);
    }

    #[test]
    fn shift_follows_modifiers() {
        let (mut app, _task) = login_app();
        app.on_modifiers(MOD_SHIFT, 0);
        assert!(app.shift);
        app.on_modifiers(0, 0);
        assert!(!app.shift);
    }

    #[test]
    fn numpad_only_types_when_numlock_is_on() {
        let (mut app, _task) = login_app();
        assert!(app.num_lock);
        assert!(app.on_key(79, true));
        app.on_modifiers(0, 0);
        assert!(!app.num_lock);
        assert!(!app.on_key(79, true));
        // 小键盘回车无论 NumLock 状态都必须能提交
        assert!(app.on_key(96, true));
    }

    #[test]
    fn submit_is_ignored_before_waking() {
        let (mut app, _task) = idle_app();
        assert!(!app.submit());
        assert!(!app.prompt.is_checking());
    }

    #[test]
    fn failed_auth_allows_retry() {
        let (mut app, _task) = login_app();
        app.prompt.push('a');
        assert!(app.submit());
        app.prompt.fail("密码错误");
        assert!(matches!(app.prompt.status(), Status::Failed(_)));
        assert!(app.prompt.is_shaking(), "失败必须抖动");
        assert!(app.on_key(30, true));
        assert!(app.on_key(96, true));
        assert!(app.prompt.is_checking());
    }

    #[test]
    fn dead_auth_thread_does_not_freeze_the_prompt() {
        let (mut app, _task) = login_app();
        assert!(app.on_key(30, true));
        assert!(app.submit());
        assert!(app.prompt.is_checking());
        // 认证线程不在、结果通道已断开：必须回到可输入状态
        assert!(!app.poll_auth());
        assert!(matches!(app.prompt.status(), Status::Failed(_)));
        assert!(app.on_key(30, true));
    }

    #[test]
    fn unlock_fades_before_returning() {
        let (mut app, _task) = login_app();
        app.stage = Stage::Unlocking;
        let motion = app.motion;
        app.fade = motion.tween(
            0.0,
            1.0,
            motion.durations().medium2,
            Easing::EmphasizedDecelerate,
        );
        assert!(app.is_animating());
        assert!(!app.fade_done());
        let mut wall = Wall::new();
        assert!(wall.step(&mut app, 100.0));
        assert!(app.fade() > 0.0);
        wall.step(&mut app, 400.0);
        assert!(app.fade_done(), "淡出结束后才允许解锁");
        // 淡出期间不再收输入
        assert!(!app.on_key(30, true));
    }

    #[test]
    fn timeout_follows_stage() {
        let (app, _task) = idle_app();
        // Cover 阶段按整秒刷新，翻页动画要卡在秒上
        let now = Instant::now();
        assert_eq!(app.timeout_ms(500, now), 500);
        assert_eq!(app.timeout_ms(999, now), 1);
        let (mut app, _task) = login_app();
        assert_eq!(app.timeout_ms(0, now), TICK_ANIM_MS, "抽屉在动要按帧刷");
        let mut wall = Wall::new();
        wall.step(&mut app, 700.0);
        // 抽屉停下后密码框是空的，光标要闪：等待间隔被压到下一个半周期，
        // 不再是一分钟才醒一次的长间隔。
        let wait = app.timeout_ms(0, Instant::now());
        assert!(
            wait <= CARET_BLINK_MS as u32,
            "光标闪烁期间必须按半周期醒来，实际 {wait}ms"
        );
    }

    #[test]
    fn caret_blinks_on_a_one_second_phase() {
        let (mut app, _task) = login_app();
        assert!(app.caret_active(), "登录层空密码要显示光标");
        let base = Instant::now();
        app.caret_anchor = base;
        app.caret_on = true;
        // 同一个半周期内不该翻转，也就不该产生重绘
        assert!(!app.sync_caret(base + Duration::from_millis(400)));
        assert!(app.caret_on);
        // 过了半周期翻成灭
        assert!(app.sync_caret(base + Duration::from_millis(1_000)));
        assert!(!app.caret_on);
        // 再过一个半周期又亮
        assert!(app.sync_caret(base + Duration::from_millis(2_000)));
        assert!(app.caret_on);
        // 下一次唤醒必须落在相位边界上，不能睡过一整个周期
        let wait = app.caret_remaining(base + Duration::from_millis(2_400));
        assert_eq!(wait, 600);
    }

    #[test]
    fn caret_hides_while_typing_and_returns_when_emptied() {
        let (mut app, _task) = login_app();
        assert!(app.caret_active());
        assert!(app.on_key(30, true), "字母键要进密码框");
        assert!(!app.caret_active(), "有圆点之后不再叠光标");
        assert!(app.on_key(14, true), "退格删掉最后一个字符");
        assert!(app.prompt.is_empty());
        assert!(app.caret_active());
        // 删空时相位重置：光标立刻是亮的，不必等半个周期
        assert!(app.caret_on);
        // 等认证结果时不画光标：那时已经不能再输入
        app.prompt.push('a');
        assert!(app.submit());
        assert!(!app.caret_active());
    }
}
