//! `.desktop` 解析已下沉到 `yl-core`，启动器与设置窗口共用同一份实现。
//!
//! 这里只做 re-export，不保留任何解析代码：改解析逻辑去 `yl_core::desktop`。

pub use yl_core::desktop::AppEntry;
