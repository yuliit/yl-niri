//! 反馈进度集的槽位编号。
//!
//! 绘制与命中测试共用同一份编号，改顺序要两边一起改。

/// 页头关闭按钮。
pub const CLOSE: usize = 0;
/// 页头「文件」按钮。
pub const FILE: usize = 1;
/// 页头「新建标签页」按钮。
pub const NEW_TAB: usize = 2;
/// 页头功能菜单按钮。
pub const MENU: usize = 3;
/// 标签行的起点，第 `i` 个标签占 `TAB + i`。
pub const TAB: usize = 4;
/// 标签行关闭按钮的起点。
pub const TAB_CLOSE: usize = TAB + MAX_TABS;
/// 「文件」下拉行的起点。
pub const FILE_ITEM: usize = TAB_CLOSE + MAX_TABS;
/// 功能面板里主题图标的起点：跟随壁纸 / 浅色 / 深色。
pub const THEME: usize = FILE_ITEM + MAX_MENU;
/// 字号滑块。
pub const SLIDER: usize = THEME + 3;
/// 功能面板各行的起点：第 `i` 个控件占 `ROW + i`。
pub const ROW: usize = SLIDER + 1;
/// 下拉选项行的起点：按控件下标 × [`MAX_OPTION`] 再偏移选项序号。
pub const OPTION: usize = ROW + MAX_ROW;
/// 对话框按钮的起点。
pub const DIALOG: usize = OPTION + MAX_OPTION * MAX_ROW;
/// 查找栏按钮的起点。
pub const SEARCH: usize = DIALOG + MAX_DIALOG;
/// 槽位总数。
pub const COUNT: usize = SEARCH + MAX_SEARCH;

/// 同时打开的标签上限。
pub const MAX_TABS: usize = 8;
/// 单个菜单的条目上限（分隔行不占槽位）。
pub const MAX_MENU: usize = 16;
/// 功能面板行数上限。
pub const MAX_ROW: usize = crate::layout::ViewControl::ALL.len();
/// 下拉选项上限：编码档位最多。
pub const MAX_OPTION: usize = crate::buffer::Encoding::ALL.len();
/// 对话框按钮上限：路径对话框两枚，未保存确认框三枚。
pub const MAX_DIALOG: usize = 3;
/// 查找栏按钮上限。
pub const MAX_SEARCH: usize = 5;
