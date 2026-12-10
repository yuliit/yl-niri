//! 锁屏主循环：建立会话锁、收键盘、把密码交给 PAM 线程。
//!
//! 认证放在独立线程里，因为 `pam_authenticate` 可能读 `/etc/pam.d`、查
//! 指纹、甚至走网络目录服务，会阻塞几百毫秒到几秒。锁屏主循环必须继续
//! 收事件（合成器可能随时要求结束会话），所以只用 channel 交互，不共享状态。

use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};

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

/// 锁屏运行状态。
struct LockApp {
    prompt: Prompt,
    /// Shift 是否按下，决定字母大小写。
    shift: bool,
    auth: Auth,
    clock: Clock,
}

impl LockApp {
    fn new(auth: Auth) -> Self {
        Self {
            prompt: Prompt::default(),
            shift: false,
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
        if !pressed {
            return false;
        }
        if let Some(ch) = keymap::text(code, self.shift) {
            return self.prompt.push(ch);
        }
        match keymap::named(code) {
            Some(NamedKey::Backspace) => self.prompt.backspace(),
            Some(NamedKey::Enter) => self.submit(),
            _ => false,
        }
    }

    /// 提交密码。空输入与验证中的重复回车都被忽略。
    fn submit(&mut self) -> bool {
        let Some(password) = self.prompt.take() else {
            return false;
        };
        if self.auth.send(password).is_err() {
            self.prompt.fail("认证服务不可用");
        }
        true
    }

    /// 取回认证结果，返回 `true` 表示可以解锁了。
    fn poll_auth(&mut self) -> bool {
        let mut unlock = false;
        while let Ok(result) = self.auth.result.try_recv() {
            match result {
                Ok(()) => unlock = true,
                Err(message) => self.prompt.fail(message),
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

/// 进入锁屏并阻塞到解锁成功。
pub fn run() -> Result<(), String> {
    let bar = load_bar();
    let tokens = Tokens::from_bar(&bar.colors, 1.0, 1.0);
    let mut app = App::connect().map_err(|error| error.to_string())?;

    let mut state = LockApp::new(Auth::spawn(pam::current_user()));
    let _ = app.lock_session().map_err(|error| error.to_string())?;

    let mut frames: HashMap<SurfaceId, Frame> = HashMap::new();
    let mut engine: Option<TextEngine> = Some(text_engine_for(&bar.font));
    let mut dirty = true;

    loop {
        let timeout = if state.prompt.is_checking() {
            TICK_CHECKING_MS
        } else {
            state.clock.millis_until_minute()
        };
        let events = app.pump(timeout).map_err(|error| error.to_string())?;

        for event in &events {
            match event {
                Event::Configured {
                    id,
                    width,
                    height,
                } => {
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
                Event::OutputsChanged => {
                    // 锁期间新接入的屏也必须立刻盖住，否则会露出桌面
                    app.ensure_lock_surfaces()
                        .map_err(|error| error.to_string())?;
                }
                Event::Input {
                    id,
                    event: InputEvent::Key { code, pressed },
                } if frames.contains_key(id) => {
                    dirty |= state.on_key(*code, *pressed);
                }
                Event::LockFinished => {
                    // 合成器要求结束锁：按协议销毁锁对象再退出
                    app.unlock_session();
                    let _ = app.pump(0);
                    return Ok(());
                }
                _ => {}
            }
        }

        if state.poll_auth() {
            app.unlock_session();
            let _ = app.pump(0);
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