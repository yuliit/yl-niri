//! `yl-lock` 可执行入口：只在 Linux + Wayland 上编译。
//!
//! 主体逻辑在 `app::run` 里，这里只做退出码透传。

mod app;

fn main() -> std::process::ExitCode {
    match app::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("yl-lock: {message}");
            std::process::ExitCode::FAILURE
        }
    }
}
