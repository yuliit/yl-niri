//! yl-bar：Material 3 三段式顶栏。
//!
//! 数据来源全部是本地的：样式读 `generated/yl-bar.toml`，时钟读系统时区，
//! 电池读 sysfs，不依赖任何第三方库。配置热重载走 `yl-ipc`：`yld` 把
//! [`yl_ipc::ComponentRequest::Reload`] 发到 `yl-bar.sock`，这里重读派生文件并重绘。
//!
//! 工作区列表来自 `ext-workspace-v1`：胶囊显示全部工作区、激活项填主色，
//! 点击即切换；合成器不支持该协议时中岛只剩时钟，不会留一排点不动的占位块。
//! 左岛在标题右侧列出当前工作区上的窗口，点一下即聚焦；窗口列表通过 niri
//! 控制接口读取，不 fork 进程。右岛是状态图标（网络、蓝牙、音量、输入法、
//! 快捷设置入口、应用托盘箭头）加电量：网络与蓝牙读 sysfs，音量问 `wpctl`，
//! 第三方图标由 `tray` 模块以 `org.kde.StatusNotifierWatcher` 宿主身份收来，
//! 但状态栏上只留一个折叠箭头，点开才在下方展开浮层把图标摆出来。
//!
//! 三段内容都可点击：左岛标题唤起启动器、窗口胶囊聚焦窗口、中岛胶囊切工作区、
//! 时钟唤起日历、右岛图标各做各的事——网络开 `nmtui`、蓝牙开 `bluetoothctl`、
//! 音量开音量面板、输入法切激活状态、快捷设置入口开面板、托盘箭头展开浮层，
//! 浮层里点图标交给应用自己激活、右键交它自己的菜单。
//! 在音量图标上滚轮调输出音量、右键切麦克风静音。悬停与按下走 `FeedbackSet`
//! 插值，动画收敛后立刻停帧回到阻塞。

mod clock;
mod flyout;
mod ime;
mod layout;
mod paint;
mod power;
mod state;
mod status;
mod tray;
mod weather;

pub mod app;
