//! `yl-settings` 的纯逻辑层：页面定义、行模型与配置读写。
//!
//! 设置面板只是 `config.toml` 的图形前端，因此这一层不持有独立状态：读写都直接作用于配置文件。

pub mod layout;
pub mod model;
pub mod paint;

pub mod account;
pub mod app;
