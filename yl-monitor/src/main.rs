//! yl-monitor 可执行入口。
//!
//! 任务管理器只在 Linux + Wayland 上运行，非 unix 目标仅保留纯逻辑层的单测能力。

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    yl_monitor::app::run()
}

#[cfg(not(unix))]
fn main() {
    eprintln!("yl-monitor 仅支持 Linux + Wayland");
}
