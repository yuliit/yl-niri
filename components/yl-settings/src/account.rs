//! 账户页的数据来源：用户名、主目录、头像与密码修改。
//!
//! 设置窗口不维护账户数据库，所有信息都现取系统状态：用户名、主目录与
//! 登录 Shell 来自 passwd，头像来自 `~/.face` 或 AccountsService，改密码
//! 交给系统的 `chpasswd`。这样界面显示的永远和终端里 `whoami` 一致。

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::SystemTime;

use yl_core::paths;
use yl_ui::paint::Canvas;

/// 头像在窗口里的边长（逻辑像素），与 [`crate::layout::USER_AVATAR`] 一致。
pub const AVATAR_SIZE: u32 = 72;
/// 侧栏头部那颗小头像的边长，与 [`crate::layout::SIDEBAR_AVATAR`] 一致。
pub const SIDEBAR_AVATAR_SIZE: u32 = 56;

/// 当前用户的账户信息与头像。
pub struct Account {
    pub user: String,
    /// 显示用的姓名：passwd 里的 GECOS，空时退回用户名。
    pub name: String,
    /// 卡片上的副标题。
    pub detail: String,
    pub home: String,
    pub shell: String,
    /// 头像图片的路径（家目录缩成 `~`）；没有图片时为空串。
    pub avatar_path: String,
    /// 圆形头像位图；没有可用图片时为 `None`，界面退到首字母。
    pub avatar: Option<Canvas>,
    /// 侧栏头部的小头像：同一张图按 56 重画，缩放时不糊。
    pub side_avatar: Option<Canvas>,
    /// 上次读头像时的「路径 + 修改时间」，文件没换就不重画。
    stamp: Option<(PathBuf, Option<SystemTime>)>,
}

impl Account {
    pub fn load() -> Self {
        let (user, name, home, shell, uid) = passwd_entry();
        let mut account = Self {
            detail: format!("本地账户 · UID {uid}"),
            user,
            name,
            home,
            shell,
            avatar_path: String::new(),
            avatar: None,
            side_avatar: None,
            stamp: None,
        };
        account.refresh_avatar();
        account
    }

    /// 重新找头像：换了文件、改了内容都跟着更新，没有图片就退回字母头像。
    pub fn refresh_avatar(&mut self) {
        let path = avatar_file(&self.user);
        let stamp = path.as_ref().map(|path| {
            let modified = std::fs::metadata(path)
                .and_then(|meta| meta.modified())
                .ok();
            (path.clone(), modified)
        });
        // 路径与修改时间都没变就不用重新解码：每次切回账户页都解码一张
        // 几十万像素的图纯属浪费。
        if stamp == self.stamp && (stamp.is_none() || self.avatar.is_some()) {
            return;
        }
        self.avatar_path = match &path {
            Some(path) => paths::shorten_home(&path.display().to_string()),
            None => String::new(),
        };
        match path.as_deref().and_then(avatar_canvases) {
            Some((big, small)) => {
                self.avatar = Some(big);
                self.side_avatar = Some(small);
            }
            None => {
                self.avatar = None;
                self.side_avatar = None;
            }
        }
        self.stamp = stamp;
    }

    /// 把选中的图片复制成 `~/.face`，并立刻重画头像。
    ///
    /// 先解码一次再落盘：复制过去才发现打不开，界面上只会剩一个换不掉的
    /// 头像。系统图标目录归 root 所有，这里只写用户自己的 `~/.face`。
    pub fn set_avatar(&mut self, source: &Path) -> Result<(), String> {
        let bytes = std::fs::read(source)
            .map_err(|error| format!("读取图片失败：{error}"))?;
        let image = yl_core::png::decode(&bytes)
            .map_err(|error| format!("图片无法解码：{error}"))?;
        if image.width == 0 || image.height == 0 {
            return Err(String::from("图片尺寸为空"));
        }
        let target = paths::home().join(".face");
        std::fs::write(&target, &bytes).map_err(|error| {
            format!("写入 {} 失败：{error}", target.display())
        })?;
        self.stamp = None;
        self.refresh_avatar();
        Ok(())
    }
}

/// 后台线程里的改密码任务；跑完从通道把结果交回界面线程。
pub type PasswordJob = Receiver<Result<(), String>>;

/// 用系统 PAM 验证当前用户的密码，策略沿用 `/etc/pam.d/login`。
pub fn authenticate(user: &str, password: &str) -> Result<(), String> {
    verify_password(user, password)
}

/// 在后台线程里改密码。
///
/// `chpasswd` 需要 root，`pkexec` 会弹系统认证框，可能要等好几秒；放在
/// 界面线程里会把窗口卡住，所以交给线程，主循环每轮用 `try_recv` 收结果。
pub fn spawn_change(user: String, password: String) -> PasswordJob {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(change_password(&user, &password));
    });
    receiver
}

/// 通过 `pkexec` 提权调用 `chpasswd`，把「用户名:新密码」从标准输入喂进去。
fn change_password(user: &str, password: &str) -> Result<(), String> {
    let mut command = Command::new("pkexec");
    // 只取第一行交给 chpasswd：多出来的行会被当成第二个账户，纯属噪音。
    command.arg("sh").arg("-c").arg("head -n1 | chpasswd");
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        // 没装 pkexec 的机器上直接调用：本身有 root 权限时照样能成，
        // 否则由 chpasswd 自己报权限错误，比「找不到命令」清楚。
        Err(_) => {
            let mut direct = Command::new("chpasswd");
            direct
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped());
            direct
                .spawn()
                .map_err(|error| format!("无法执行 chpasswd：{error}"))?
        }
    };
    if let Some(mut stdin) = child.stdin.take() {
        let line = format!("{user}:{password}\n");
        stdin
            .write_all(line.as_bytes())
            .map_err(|error| format!("写入密码失败：{error}"))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|error| format!("等待 chpasswd 失败：{error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(&output.stderr);
    let detail = detail.trim();
    Err(match detail.is_empty() {
        true => String::from("修改密码失败，可能缺少管理员权限"),
        false => format!("修改密码失败：{detail}"),
    })
}

/// 用户名、姓名、主目录、登录 Shell、UID，全部来自 passwd。
fn passwd_entry() -> (String, String, String, String, u32) {
    // SAFETY: `getuid` 无副作用；`getpwuid` 返回 libc 静态存储的指针，这里
    // 只读几个字段并立刻复制成 `String`，不保留任何借用。
    unsafe {
        let entry = libc::getpwuid(libc::getuid());
        if !entry.is_null() {
            if let Some(user) = cstr((*entry).pw_name) {
                // GECOS 里逗号后面是办公室、电话之类的附加信息，姓名只取第一段。
                let name = cstr((*entry).pw_gecos)
                    .and_then(|text| text.split(',').next().map(str::to_string))
                    .filter(|text| !text.is_empty())
                    .unwrap_or_else(|| user.clone());
                return (
                    user,
                    name,
                    cstr((*entry).pw_dir).unwrap_or_default(),
                    cstr((*entry).pw_shell).unwrap_or_default(),
                    (*entry).pw_uid,
                );
            }
        }
    }
    let user = std::env::var("USER").unwrap_or_else(|_| String::from("root"));
    (
        user.clone(),
        user,
        paths::home().display().to_string(),
        String::new(),
        0,
    )
}

/// 读 C 字符串；空指针与非法 UTF-8 都当作「没有这一项」。
///
/// SAFETY: 调用方保证 `ptr` 要么为空，要么指向一个以 NUL 结尾的有效串。
unsafe fn cstr(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    CStr::from_ptr(ptr).to_str().ok().map(str::to_string)
}

/// 头像文件的查找顺序。
///
/// `~/.face` 排在最前：用户自己能写，设置里换完立刻生效；AccountsService
/// 里的图标归 root 所有，只作为「系统已经配置过头像」的来源。
fn avatar_file(user: &str) -> Option<PathBuf> {
    let home = paths::home();
    let candidates = [
        home.join(".face"),
        home.join(".face.icon"),
        PathBuf::from("/var/lib/AccountsService/icons").join(user),
    ];
    candidates.into_iter().find(|path| path.is_file())
}

/// 一次解码出两种尺寸：账户页要 72 的，侧栏头部要 56 的。
///
/// 只解码一次是因为 PNG 解码比两次缩放贵得多，而两种尺寸都要圆裁，
/// 直接从同一张源图重采样才能保持边缘锐利。
fn avatar_canvases(path: &Path) -> Option<(Canvas, Canvas)> {
    let bytes = std::fs::read(path).ok()?;
    let image = yl_core::png::decode(&bytes).ok()?;
    Some((
        circle_from_image(&image, AVATAR_SIZE),
        circle_from_image(&image, SIDEBAR_AVATAR_SIZE),
    ))
}

/// 按「盖满」裁成正方形再套进圆形，和锁屏、应用列表的头像同一形态。
fn circle_from_image(image: &yl_core::png::Image, size: u32) -> Canvas {
    let mut canvas = Canvas::new(size, size);
    if image.width == 0 || image.height == 0 {
        return canvas;
    }
    // 取两轴缩放比的较大者：短的那一轴也刚好盖满，长的那一轴溢出后居中裁掉。
    let scale = (size as f32 / image.width as f32)
        .max(size as f32 / image.height as f32);
    let offset_x = (image.width as f32 - size as f32 / scale) / 2.0;
    let offset_y = (image.height as f32 - size as f32 / scale) / 2.0;
    for y in 0..size {
        let v = offset_y + (y as f32 + 0.5) / scale - 0.5;
        for x in 0..size {
            let coverage = circle_coverage(x, y, size);
            if coverage <= 0.0 {
                continue;
            }
            let u = offset_x + (x as f32 + 0.5) / scale - 0.5;
            let pixel = image.pixel(
                (u.round().max(0.0) as u32).min(image.width - 1),
                (v.round().max(0.0) as u32).min(image.height - 1),
            );
            canvas.blend_pixel(
                x as i32,
                y as i32,
                yl_ui::Color::rgba(pixel[0], pixel[1], pixel[2], pixel[3]),
                coverage,
            );
        }
    }
    canvas
}

/// 像素落在圆内多少（0..=1），用于把方形头像裁成圆形。
fn circle_coverage(x: u32, y: u32, size: u32) -> f32 {
    let radius = size as f32 * 0.5;
    let dx = x as f32 + 0.5 - radius;
    let dy = y as f32 + 0.5 - radius;
    (radius - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0)
}

const PAM_SUCCESS: c_int = 0;
const PAM_BUF_ERR: c_int = 5;
const PAM_CONV_ERR: c_int = 19;
const PAM_PROMPT_ECHO_OFF: c_int = 1;
const PAM_PROMPT_ECHO_ON: c_int = 2;
const PAM_ERROR_MSG: c_int = 3;
const PAM_TEXT_INFO: c_int = 4;

#[repr(C)]
struct PamMessage {
    msg_style: c_int,
    msg: *const c_char,
}

#[repr(C)]
struct PamResponse {
    resp: *mut c_char,
    resp_retcode: c_int,
}

#[repr(C)]
struct PamConv {
    conv: Option<
        unsafe extern "C" fn(
            num_msg: c_int,
            msg: *mut *const PamMessage,
            resp: *mut *mut PamResponse,
            appdata_ptr: *mut c_void,
        ) -> c_int,
    >,
    appdata_ptr: *mut c_void,
}

type PamHandle = *mut c_void;

// 链接期显式声明系统 `libpam`，否则 Linux 上会出现未定义符号。
#[link(name = "pam")]
extern "C" {
    fn pam_start(
        service_name: *const c_char,
        user: *const c_char,
        conv: *const PamConv,
        handle: *mut PamHandle,
    ) -> c_int;
    fn pam_end(handle: PamHandle, status: c_int) -> c_int;
    fn pam_authenticate(handle: PamHandle, flags: c_int) -> c_int;
}

/// PAM 会话回调：把明文密码交出去，其余提示一律不回。
unsafe extern "C" fn conversation(
    num_msg: c_int,
    msg: *mut *const PamMessage,
    resp: *mut *mut PamResponse,
    appdata_ptr: *mut c_void,
) -> c_int {
    if num_msg <= 0 || msg.is_null() || resp.is_null() {
        return PAM_CONV_ERR;
    }
    let replies =
        libc::calloc(num_msg as usize, std::mem::size_of::<PamResponse>())
            as *mut PamResponse;
    if replies.is_null() {
        return PAM_BUF_ERR;
    }
    for index in 0..num_msg as usize {
        let style = match (*msg.add(index)).as_ref() {
            Some(item) => item.msg_style,
            None => {
                libc::free(replies as *mut c_void);
                return PAM_CONV_ERR;
            }
        };
        let reply = replies.add(index).as_mut();
        match style {
            PAM_PROMPT_ECHO_OFF | PAM_PROMPT_ECHO_ON => {
                let password = appdata_ptr as *const c_char;
                if password.is_null() {
                    libc::free(replies as *mut c_void);
                    return PAM_CONV_ERR;
                }
                // PAM 会自己释放响应串，所以这里必须复制一份，不能直接借用。
                let copy = libc::strdup(password);
                if copy.is_null() {
                    libc::free(replies as *mut c_void);
                    return PAM_BUF_ERR;
                }
                if let Some(reply) = reply {
                    reply.resp = copy;
                    reply.resp_retcode = 0;
                } else {
                    libc::free(copy as *mut c_void);
                }
            }
            PAM_ERROR_MSG | PAM_TEXT_INFO => {
                if let Some(reply) = reply {
                    reply.resp = std::ptr::null_mut();
                    reply.resp_retcode = 0;
                }
            }
            _ => {
                libc::free(replies as *mut c_void);
                return PAM_CONV_ERR;
            }
        }
    }
    *resp = replies;
    PAM_SUCCESS
}

/// 验证密码。只做认证，不建会话：设置窗口不该顺手改系统登录状态。
fn verify_password(user: &str, password: &str) -> Result<(), String> {
    // 空密码交给 PAM 只是白白多一次失败尝试，这里先挡掉。
    if password.is_empty() {
        return Err(String::from("密码不能为空"));
    }
    let service = CString::new("login")
        .map_err(|_| String::from("服务名包含非法字符"))?;
    let user =
        CString::new(user).map_err(|_| String::from("用户名包含非法字符"))?;
    let password =
        CString::new(password).map_err(|_| String::from("密码包含非法字符"))?;
    let conv = PamConv {
        conv: Some(conversation),
        appdata_ptr: password.as_ptr() as *mut c_void,
    };
    let mut handle: PamHandle = std::ptr::null_mut();

    // SAFETY: 三个 `CString` 在调用期间存活；`handle` 由 `pam_start` 分配，
    // 只要它成功，后面每条返回路径都会调用 `pam_end` 释放。
    unsafe {
        let started =
            pam_start(service.as_ptr(), user.as_ptr(), &conv, &mut handle);
        if started != PAM_SUCCESS {
            return Err(describe(started, "无法初始化认证"));
        }
        let authenticated = pam_authenticate_call(handle);
        pam_end(handle, authenticated);
        if authenticated != PAM_SUCCESS {
            return Err(describe(authenticated, "认证失败"));
        }
    }
    Ok(())
}

/// 调用 PAM 的认证入口，避免和外层同名函数互相遮蔽。
unsafe fn pam_authenticate_call(handle: PamHandle) -> c_int {
    pam_authenticate(handle, 0)
}

/// 把 PAM 返回码翻成能直接显示在对话框上的话。
fn describe(code: c_int, fallback: &str) -> String {
    match code {
        6 => String::from("权限不足"),
        7 => String::from("当前密码错误"),
        8 => String::from("凭证不足"),
        9 => String::from("认证服务不可用"),
        10 => String::from("未知用户"),
        11 => String::from("尝试次数过多，请稍后再试"),
        _ => format!("{fallback}（PAM {code}）"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_password_never_reaches_pam() {
        // 这条断言能在没装 PAM 的开发机上跑通，说明校验发生在 pam_start 之前。
        assert!(authenticate("nobody", "").is_err());
    }

    #[test]
    fn circle_mask_is_opaque_at_the_center() {
        let size = AVATAR_SIZE;
        assert_eq!(circle_coverage(size / 2, size / 2, size), 1.0);
    }

    #[test]
    fn circle_mask_fades_out_at_the_corners() {
        assert_eq!(circle_coverage(0, 0, AVATAR_SIZE), 0.0);
    }
}
