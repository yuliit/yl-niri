//! `yl-term` 的纯逻辑层：屏幕模型、VT 解析、字符格绘制、选区与按键编码。
//!
//! 这一层不碰 Wayland、不碰 PTY、不起线程，因此可以在任意平台跑单测；
//! 真正把字节喂进来的是二进制侧的 `pty` 与 `app` 模块，剪贴板读写也只在
//! `clipboard` 里对接 `wl-copy` / `wl-paste`。提示符 [`prompt`] 生成的 rc 脚本
//! 同样只是字符串产物，落盘位置由 `yl-core::paths` 决定。
//!
//! 分层约定与其它组件一致：谁产生数据谁负责模型，谁拥有画布谁负责像素。
//! 终端把「解析字节」与「画成像素」拆开，是为了让 VT 行为可以脱离图形环境
//! 逐字节断言——终端模拟器的绝大多数 bug 都在这一层。选区用绝对行号表达
//! （滚动会让视图坐标漂移），因此文本抽取不随历史移动而错位。

pub mod grid;
pub mod input;
pub mod layout;
pub mod paint;
pub mod prompt;
pub mod select;
pub mod vt;

pub mod app;
pub mod clipboard;
pub mod pty;
