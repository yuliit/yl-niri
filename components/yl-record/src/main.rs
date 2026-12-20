//! `yl-record` 二进制入口。
//!
//! 窗口与采集依赖 Linux 侧的 Wayland 与 `wf-recorder`。

fn main() -> std::process::ExitCode {
    yl_record::app::run()
}
