//! yl-music 可执行入口。
//!
//! 播放器运行在 Linux + Wayland 上。

fn main() -> std::process::ExitCode {
    yl_music::app::run()
}
