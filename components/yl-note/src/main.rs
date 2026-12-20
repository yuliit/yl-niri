//! yl-note 可执行入口。
//!
//! 编辑器运行在 Linux + Wayland 上。

fn main() -> std::process::ExitCode {
    yl_note::app::run()
}
