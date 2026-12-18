//! PAM 认证：直接链接系统 `libpam`，不引第三方 crate。
//!
//! 只走两步：`pam_authenticate` 验密码，`pam_acct_mgmt` 确认账户还能登录。
//! 会话建立（`pam_open_session`）留给登录管理器，锁屏只需要判断「这个人
//! 是不是本人」，不该顺手改系统状态。
//!
//! 明文密码在调用方转成 `CString` 后只在本次调用期间存在，函数返回时即释放。

use std::ffi::{c_char, c_int, c_void, CStr, CString};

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
    fn pam_acct_mgmt(handle: PamHandle, flags: c_int) -> c_int;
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
                // PAM 会自己释放响应串，所以这里必须复制一份，不能直接借用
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

/// 当前登录用户的用户名，取不到时退回 `$USER`。
pub fn current_user() -> String {
    // SAFETY: `getuid` 无副作用；`getpwuid` 返回的指针属于 libc 静态存储，
    // 这里只读 `pw_name` 并立刻复制成 `String`，不保留任何借用。
    unsafe {
        let entry = libc::getpwuid(libc::getuid());
        if !entry.is_null() {
            let name = (*entry).pw_name;
            if !name.is_null() {
                if let Ok(text) = CStr::from_ptr(name).to_str() {
                    return text.to_string();
                }
            }
        }
    }
    std::env::var("USER").unwrap_or_else(|_| "root".to_string())
}

/// 用 PAM 验证 `user` 的密码。`service` 一般是 `login`。
pub fn authenticate(
    service: &str,
    user: &str,
    password: &str,
) -> Result<(), String> {
    // 空密码交给 PAM 只是白白多一次失败尝试，这里先挡掉
    if password.is_empty() {
        return Err("密码不能为空".to_string());
    }
    let service =
        CString::new(service).map_err(|_| "服务名包含非法字符".to_string())?;
    let user =
        CString::new(user).map_err(|_| "用户名包含非法字符".to_string())?;
    let password =
        CString::new(password).map_err(|_| "密码包含非法字符".to_string())?;

    let conv = PamConv {
        conv: Some(conversation),
        appdata_ptr: password.as_ptr() as *mut c_void,
    };
    let mut handle: PamHandle = std::ptr::null_mut();

    // SAFETY: 三个 `CString` 在调用期间存活；`handle` 由 `pam_start` 分配，
    // 只要 `pam_start` 成功，后面每条返回路径都会调用 `pam_end` 释放它。
    unsafe {
        let started =
            pam_start(service.as_ptr(), user.as_ptr(), &conv, &mut handle);
        if started != PAM_SUCCESS {
            return Err(describe(started, "无法初始化认证"));
        }
        let authenticated = pam_authenticate(handle, 0);
        if authenticated != PAM_SUCCESS {
            pam_end(handle, authenticated);
            return Err(describe(authenticated, "认证失败"));
        }
        let account = pam_acct_mgmt(handle, 0);
        pam_end(handle, account);
        if account != PAM_SUCCESS {
            return Err(describe(account, "账户当前不可用"));
        }
    }
    Ok(())
}

/// 把 PAM 返回码翻成能直接显示在锁屏上的话。
fn describe(code: c_int, fallback: &str) -> String {
    match code {
        6 => "权限不足".to_string(),
        7 => "密码错误".to_string(),
        8 => "凭证不足".to_string(),
        9 => "认证服务不可用".to_string(),
        10 => "未知用户".to_string(),
        11 => "尝试次数过多，请稍后再试".to_string(),
        _ => format!("{fallback}（PAM {code}）"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_password_never_reaches_pam() {
        // 这条断言能在没装 PAM 的开发机上跑通，说明校验发生在 pam_start 之前
        assert!(authenticate("login", "nobody", "").is_err());
    }

    #[test]
    fn nul_bytes_are_rejected() {
        assert!(authenticate("login", "nobody", "a\0b").is_err());
    }

    #[test]
    fn current_user_is_not_empty() {
        assert!(!current_user().is_empty());
    }
}
