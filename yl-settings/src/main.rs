//! yl-settings 可执行入口。
//!
//! 设置窗口只在 Linux + Wayland 上运行；非 unix 目标保留纯逻辑层单测能力。

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    yl_settings::app::run()
}

#[cfg(not(unix))]
fn main() {
    eprintln!("yl-settings 仅支持 Linux + Wayland");
}
