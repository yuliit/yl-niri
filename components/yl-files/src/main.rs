//! yl-files 可执行入口。
//!
//! 文件管理器运行在 Linux + Wayland 上。

fn main() -> std::process::ExitCode {
    yl_files::app::run()
}
