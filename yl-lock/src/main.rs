//! `yl-lock` 可执行入口：只在 Linux + Wayland 上编译。
//!
//! 主体逻辑放在 `app` 里，这里只做退出码转换，方便非 Unix 平台上给出
//! 一句明确的「不支持」而不是一堆链接错误。

#[cfg(unix)]
mod app;

fn main() -> std::process::ExitCode {
    #[cfg(unix)]
    {
        match app::run() {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("yl-lock: {message}");
                std::process::ExitCode::FAILURE
            }
        }
    }
    #[cfg(not(unix))]
    {
        eprintln!("yl-lock 仅支持 Linux + Wayland");
        std::process::ExitCode::FAILURE
    }
}
