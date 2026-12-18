//! `yl-record` 二进制入口。
//!
//! 非 Unix 目标只保留单测能力：窗口与采集依赖 Linux 侧的 Wayland 与 `wf-recorder`。

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    yl_record::app::run()
}

#[cfg(not(unix))]
fn main() {
    eprintln!("yl-record 仅在 Linux（Wayland）上运行");
}
