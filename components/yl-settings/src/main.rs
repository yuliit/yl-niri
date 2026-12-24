//! yl-settings 可执行入口。
//!
//! 主体逻辑在 `app::run` 里，这里只做退出码透传。

fn main() -> std::process::ExitCode {
    yl_settings::app::run()
}
