//! yl-music 可执行入口。
//!
//! 播放器只在 Linux + Wayland 上运行；非 unix 目标保留纯逻辑层单测能力。

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    yl_music::app::run()
}

#[cfg(not(unix))]
fn main() {
    eprintln!("yl-music 仅支持 Linux + Wayland");
}
