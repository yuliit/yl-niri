//! `yl-video` 二进制入口。
//!
//! 主体逻辑在 `app::run` 里，这里只做退出码透传；解码依赖 Linux 侧的 Wayland
//! 与 ffmpeg。

fn main() -> std::process::ExitCode {
    yl_video::app::run()
}
