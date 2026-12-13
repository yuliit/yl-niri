//! 锁屏主循环：建立会话锁、收键盘、把密码交给 PAM 线程。
//!
//! 认证放在独立线程里，因为 `pam_authenticate` 可能读 `/etc/pam.d`、查
//! 指纹、甚至走网络目录服务，会阻塞几百毫秒到几秒。锁屏主循环必须继续
//! 收事件（合成器可能随时要求结束会话），所以只用 channel 交互，不共享状态。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};

use yl_core::keymap::{self, NamedKey};
use yl_lock::clock::Clock;
use yl_lock::paint;
use yl_lock::pam;
use yl_lock::prompt::Prompt;
use yl_ui::{load_bar, text_engine_for, Frame, TextEngine, Tokens};
use yl_wayland::{App, Event, InputEvent, SurfaceId};

/// 等认证结果时的唤醒间隔。
const TICK_CHECKING_MS: u32 = 100;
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

/// 锁屏运行状态。
struct LockApp {
    prompt: Prompt,
    /// Shift 是否按下，决定字母大小写。
    shift: bool,
    /// CapsLock 是否打开；合成器通过 `Modifiers` 事件给出权威值。
    caps: bool,
    /// NumLock 是否打开：只有打开时小键盘才是数字。
    num_lock: bool,
    auth: Auth,
    clock: Clock,
}

impl LockApp {
    fn new(auth: Auth) -> Self {
        Self {
            prompt: Prompt::default(),
            shift: false,
            caps: false,
            num_lock: true,
            auth,
            clock: local_clock(),
        }
    }

    /// 处理一个按键，返回是否需要重绘。
    fn on_key(&mut self, code: u32, pressed: bool) -> bool {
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
        if let Some(ch) = keymap::text_with_caps(code, self.shift, self.caps) {
            return self.prompt.push(ch);
        }
        if self.num_lock {
            if let Some(ch) = keymap::numpad_text(code) {
                return self.prompt.push(ch);
            }
        }
        match keymap::named(code) {
            Some(NamedKey::Backspace) => self.prompt.backspace(),
            Some(NamedKey::Enter) => self.submit(),
            _ => false,
        }
    }

    /// 同步合成器给出的修饰键状态。
    ///
    /// 键盘焦点刚进入锁表面时本地并不知道 CapsLock 是否已经打开，只靠
    /// 按键翻转会一直差一位，所以以合成器的 `locked` 位为准。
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

    /// 提交密码。空输入与验证中的重复回车都被忽略。
    fn submit(&mut self) -> bool {
        let Some(password) = self.prompt.take() else {
            return false;
        };
        trace(format!("提交密码（{} 字符）", password.chars().count()));
        if self.auth.send(password).is_err() {
            self.prompt.fail("认证服务不可用");
        }
        true
    }

    /// 取回认证结果，返回 `true` 表示可以解锁了。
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
                    self.prompt.fail(message);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    // 认证线程意外退出时必须把界面从「验证中」拉回来：
                    // 否则锁屏会永远吞掉新按键，用户再也输不进密码。
                    trace("认证线程已退出");
                    self.prompt.fail("认证服务不可用");
                    break;
                }
            }
        }
        unlock
    }

    /// 时间走字后需要重绘。
    fn refresh_clock(&mut self) -> bool {
        let now = local_clock();
        if now.hour == self.clock.hour
            && now.minute == self.clock.minute
            && now.day == self.clock.day
        {
            return false;
        }
        self.clock = now;
        true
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
/// 这是「减少驻留时间」而不是「保证不可恢复」：分配器可能已经在别处留下了
/// 副本，真要彻底杜绝得靠 `mlock` 与全链路零拷贝，成本远超收益。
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

/// 安装信号处理器：锁屏被外部终止时先解除锁再退出。
///
/// 合成器在锁屏客户端「异常断开」时的处理各不相同，有的会直接保持锁定并
/// 显示黑屏。把 SIGINT/SIGTERM/SIGHUP 接管成「先 unlock_and_destroy 再退出」，
/// 用户在 TTY 里 Ctrl+C 或 kill 掉进程时就不会把会话锁死在黑屏上。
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

/// 解除锁屏并把请求发出去。
fn unlock(app: &mut App, reason: &str) {
    trace(format!("解除锁屏（{reason}）"));
    app.unlock_session();
    let _ = app.pump(0);
}

/// 进入锁屏并阻塞到解锁成功。
pub fn run() -> Result<(), String> {
    install_signal_handlers();

    let bar = load_bar();
    let tokens = Tokens::from_bar(&bar.colors, 1.0, 1.0);
    let mut app = App::connect().map_err(|error| error.to_string())?;

    let user = pam::current_user();
    trace(format!("锁屏启动，用户 {user}，PAM 服务 {PAM_SERVICE}"));
    let mut state = LockApp::new(Auth::spawn(user));
    let ids = app.lock_session().map_err(|error| error.to_string())?;
    trace(format!("锁表面：{ids:?}"));

    let mut frames: HashMap<SurfaceId, Frame> = HashMap::new();
    let mut engine: Option<TextEngine> = Some(text_engine_for(&bar.font));
    let mut dirty = true;

    loop {
        if INTERRUPTED.load(Ordering::SeqCst) {
            unlock(&mut app, "收到终止信号");
            return Ok(());
        }

        let timeout = if state.prompt.is_checking() {
            TICK_CHECKING_MS
        } else {
            state.clock.millis_until_minute()
        };
        let events = app.pump(timeout).map_err(|error| {
            trace(format!("Wayland 事件循环出错：{error}"));
            error.to_string()
        })?;

        for event in &events {
            match event {
                Event::Configured {
                    id,
                    width,
                    height,
                } => {
                    trace(format!("表面 {id} 配置为 {width}×{height}"));
                    let text = engine.take().unwrap_or_else(|| text_engine_for(&bar.font));
                    frames.insert(*id, Frame::new(*width, *height, tokens, text));
                    dirty = true;
                }
                Event::Closed { id } => {
                    if let Some(frame) = frames.remove(id) {
                        engine = Some(frame.text);
                    }
                    dirty = true;
                }
                Event::Locked => {
                    trace("会话已锁定");
                }
                Event::OutputsChanged => {
                    // 锁期间新接入的屏也必须立刻盖住，否则会露出桌面
                    app.ensure_lock_surfaces()
                        .map_err(|error| error.to_string())?;
                }
                Event::Input {
                    id,
                    event: InputEvent::Key { code, pressed },
                } if frames.contains_key(id) => {
                    trace(format!("按键 {code} pressed={pressed}"));
                    dirty |= state.on_key(*code, *pressed);
                }
                Event::Input {
                    id,
                    event: InputEvent::Modifiers {
                        depressed,
                        locked,
                        ..
                    },
                } if frames.contains_key(id) => {
                    state.on_modifiers(*depressed, *locked);
                }
                Event::Input {
                    id,
                    event: InputEvent::Key { code, pressed },
                } => {
                    // 走到这里说明按键确实到了客户端，但对应表面还没配置好：
                    // 这是「输密码没反应」排查中最关键的一条线索。
                    trace(format!(
                        "表面 {id} 尚未就绪，忽略按键 {code} pressed={pressed}"
                    ));
                }
                Event::LockFinished => {
                    // 合成器要求结束锁：按协议销毁锁对象再退出
                    unlock(&mut app, "合成器结束会话锁");
                    return Ok(());
                }
                _ => {}
            }
        }

        if state.poll_auth() {
            unlock(&mut app, "认证通过");
            return Ok(());
        }
        dirty |= state.refresh_clock();

        if !dirty {
            continue;
        }

        for (id, frame) in frames.iter_mut() {
            paint::draw(frame, &bar, &state.clock, &state.prompt);
            let (width, height) = (frame.canvas.width(), frame.canvas.height());
            let pixels = frame.to_argb8888();
            app.commit_frame(*id, &pixels, width, height)
                .map_err(|error| error.to_string())?;
        }
        dirty = false;
    }
}

/// 本地时区下的当前时间。
///
/// 时区偏移交给 `localtime_r`，换算回年月日交给 `yl-core` 的纯整数实现，
/// 这样既不用引入时区数据库，也不需要在锁屏里做日期运算。
fn local_clock() -> Clock {
    let mut seconds: libc::time_t = 0;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: `time` 传有效指针写入时间戳；`localtime_r` 只写我们提供的 `tm`。
    unsafe {
        libc::time(&mut seconds);
        libc::localtime_r(&seconds, &mut tm);
    }
    Clock::from_epoch_seconds(seconds + tm.tm_gmtoff)
}

#[cfg(test)]
mod tests {
    use super::*;
    use yl_lock::prompt::Status;

    /// 造一个不启动认证线程的 `LockApp`：结果通道的发送端当场丢弃，
    /// 等价于「认证线程已经没了」。
    fn idle_app() -> (LockApp, Receiver<String>) {
        let (task, task_rx) = channel::<String>();
        let (done, result) = channel::<Result<(), String>>();
        drop(done);
        (LockApp::new(Auth { tx: task, result }), task_rx)
    }

    #[test]
    fn caps_lock_toggles_and_follows_compositor() {
        let (mut app, _task) = idle_app();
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
        let (mut app, _task) = idle_app();
        app.on_modifiers(MOD_SHIFT, 0);
        assert!(app.shift);
        app.on_modifiers(0, 0);
        assert!(!app.shift);
    }

    #[test]
    fn numpad_only_types_when_numlock_is_on() {
        let (mut app, _task) = idle_app();
        assert!(app.num_lock);
        assert!(app.on_key(79, true));
        app.on_modifiers(0, 0);
        assert!(!app.num_lock);
        assert!(!app.on_key(79, true));
        // 小键盘回车无论 NumLock 状态都必须能提交
        assert!(app.on_key(96, true));
    }

    #[test]
    fn failed_auth_allows_retry() {
        let (mut app, _task) = idle_app();
        app.prompt.push('a');
        assert!(app.submit());
        app.prompt.fail("密码错误");
        assert!(matches!(app.prompt.status(), Status::Failed(_)));
        assert!(app.on_key(30, true));
        assert!(app.on_key(96, true));
        assert!(app.prompt.is_checking());
    }

    #[test]
    fn dead_auth_thread_does_not_freeze_the_prompt() {
        let (mut app, _task) = idle_app();
        assert!(app.on_key(30, true));
        assert!(app.submit());
        assert!(app.prompt.is_checking());
        // 认证线程不在、结果通道已断开：必须回到可输入状态
        assert!(!app.poll_auth());
        assert!(matches!(app.prompt.status(), Status::Failed(_)));
        assert!(app.on_key(30, true));
    }
}