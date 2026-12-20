//! yl-pic 可执行入口。
//!
//! 图片查看器运行在 Linux + Wayland 上。

fn main() -> std::process::ExitCode {
    yl_pic::app::run()
}
