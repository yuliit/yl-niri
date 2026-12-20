//! yl-monitor 可执行入口。
//!
//! 任务管理器运行在 Linux + Wayland 上。

fn main() -> std::process::ExitCode {
    yl_monitor::app::run()
}
