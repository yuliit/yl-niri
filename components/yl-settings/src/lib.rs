//! `yl-settings` 的纯逻辑层：页面定义、行模型与配置读写。
//!
//! 设置面板只是 `config.toml` 的图形前端，因此这一层不持有任何独立状态：
//! 每一行的值都从配置文件文本里读出来，改动再用 [`yl_core::toml_patch`]
//! 写回去。这样手改配置与界面改动永远走同一份真相，不会出现「界面里显示
//! 的和我文件里写的不一致」。
//!
//! 账户页的数据（用户名、主目录、头像、改密码）同样现取系统状态，见
//! [`account`]；页面与行的排版在 [`layout`] / [`model`]，绘制在 [`paint`]。

pub mod layout;
pub mod model;
pub mod paint;

pub mod account;
pub mod app;
