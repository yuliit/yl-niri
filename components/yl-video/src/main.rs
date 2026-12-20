//! `yl-video` 二进制入口。
//!
//! 窗口与解码依赖 Linux 侧的 Wayland 与 ffmpeg。

fn main() -> std::process::ExitCode {
    yl_video::app::run()
}
