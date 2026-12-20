//! yl-settings 可执行入口。
//!
//! 设置窗口运行在 Linux + Wayland 上。

fn main() -> std::process::ExitCode {
    yl_settings::app::run()
}
