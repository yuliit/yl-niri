//! yl-term 可执行入口。
//!
//! 终端运行在 Linux + Wayland 上。

fn main() -> std::process::ExitCode {
    yl_term::app::run()
}
