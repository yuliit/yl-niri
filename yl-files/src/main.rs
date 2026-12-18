//! yl-files 可执行入口。
//!
//! 文件管理器只在 Linux + Wayland 上运行，非 unix 目标仅保留纯逻辑层的单测能力。

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    yl_files::app::run()
}

#[cfg(not(unix))]
fn main() {
    eprintln!("yl-files 仅支持 Linux + Wayland");
}
