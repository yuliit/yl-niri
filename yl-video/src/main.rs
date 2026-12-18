//! `yl-video` 二进制入口。
//!
//! 非 Unix 目标只保留单测能力：窗口与解码依赖 Linux 侧的 Wayland 与 ffmpeg。

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    yl_video::app::run()
}

#[cfg(not(unix))]
fn main() {
    eprintln!("yl-video 仅在 Linux（Wayland）上运行");
}
