//! 面板几何：把「视图 + 内容条数」算成一组矩形。
//!
//! 面板是居中浮层，宽度固定，高度随视图变化；表面尺寸变化时必须重建
//! layer（合成器不会自动改已提交表面的尺寸），所以这里把高度算成整数，
//! 上层可以直接拿去比对。

use yl_core::civil::{YearMonth, WEEKDAYS};
use yl_ui::geom::Rect;
use yl_ui::Spacing;

use crate::view::{IpMode, NetEdit, NetStage, Panel, View};

/// 面板宽度。
pub const WIDTH: u32 = 620;
/// 面板四周留给投影的透明边距。
///
/// 面板是居中浮层，没有投影就会「贴」在背景上；投影要画在面板轮廓之外，
/// 所以表面尺寸比面板本体大出两圈边距。
pub const SHADOW: f32 = 12.0;
/// 外内边距，取自统一间距刻度。
pub const PAD: f32 = Spacing::standard().pad();
/// 搜索框高度。
///
/// 取 56 而不是 48：M3 的搜索栏就是 56，且面板里它是唯一的输入入口，
/// 高度够大才有「主操作」的分量。
pub const SEARCH_H: f32 = 56.0;
/// 结果行高度。
pub const ROW_H: f32 = 56.0;
/// 最多显示多少条结果。真源在 [`crate::view::VISIBLE_ROWS`]：滚动窗口的
/// 计算也在那边，两处用同一个数才不会「选到了却画不出来」。
pub const VISIBLE_ROWS: usize = crate::view::VISIBLE_ROWS;
/// 底部提示条高度。
pub const FOOTER_H: f32 = 32.0;
/// 搜索框与列表之间的间距。
pub const GAP: f32 = Spacing::standard().gap();
/// 快捷设置磁贴高度。
pub const TILE_H: f32 = 104.0;
/// 快捷设置列数。
pub const TILE_COLS: usize = 3;
/// 快捷设置底部说明行高度。
pub const QUICK_NOTICE_H: f32 = 28.0;
/// 电源菜单的行高度。
///
/// 比磁贴矮一半：一行只放「图标 + 名字」，没有状态值要显示，做成磁贴那么高
/// 反而显得空。60 与 WiFi 行一致，三行加起来正好一屏能扫完。
pub const POWER_ROW_H: f32 = 60.0;
/// 壁纸菜单的行高度。
///
/// 一行只放风格名与字面量，没有图标也没有副标题，比电源行再矮一点；
/// 九行加起来仍在两行磁贴的高度以内，换菜单时面板不会突然拔高一大截。
pub const WALL_ROW_H: f32 = 46.0;
/// 日历表头高度。
pub const CAL_HEAD_H: f32 = 48.0;
/// 星期标题行高度。
pub const CAL_WEEK_H: f32 = 28.0;
/// 日历单元格高度。
pub const CAL_CELL_H: f32 = 40.0;
/// 日历翻页按钮边长。
pub const CAL_BUTTON: f32 = 36.0;
/// 结果行左侧字母头像边长。
pub const ROW_AVATAR: f32 = 36.0;
/// 头像与文字之间的间距。
pub const ROW_TEXT_GAP: f32 = 14.0;
/// 音量行高度：一行里要放图标、滑块与百分比三样，比普通结果行更高。
pub const AUDIO_ROW_H: f32 = 72.0;
/// 音量行里滑块的可交互高度：轨道画在中央，拇指圆点要留出上下余量。
pub const AUDIO_TRACK_H: f32 = 28.0;
/// 音量行左侧图标与滑块的间距。
pub const AUDIO_GAP: f32 = 16.0;
/// 音量行右侧百分比文字的固定宽度，保证两行滑块右端对齐。
///
/// 必须容得下最长的读数 `100%`：默认字号下它实测 53px，原来的 52 刚好差
/// 一像素，拖到 100% 时就会被截成 `…`。这里留一点余量，并且文字右对齐，
/// 个位数涨到三位数时只往左长，`%` 不会跟着跳。
pub const AUDIO_VALUE_W: f32 = 60.0;
/// 音量行左侧静音按钮的边长。
pub const AUDIO_MUTE: f32 = 34.0;
/// 网络行高度：网卡名、连接状态、地址三行文字要排下。
pub const NET_ROW_H: f32 = 68.0;
/// 网络视图最多显示几块网卡。多于此数目的网卡极少见，面板不为此加滚动条。
pub const NET_MAX_ROWS: usize = 4;
/// 网络行左侧网卡图标的边长。
pub const NET_ICON: f32 = 22.0;
/// 网络表单里每个字段行的高度。
pub const NET_FIELD_H: f32 = 52.0;
/// IP 设置页顶部网卡信息卡片的高度：图标 + 网卡名 + 连接名 + 实时地址。
pub const NET_HEAD_H: f32 = 68.0;
/// 分配方式分段控件的高度。
///
/// 40 是 Win11 分段控件的标准高度：再矮点击目标就不到 44 的可触面积，
/// 再高会把下面四行字段挤到需要滚动。
pub const NET_SEG_H: f32 = 40.0;
/// WiFi 行高度：热点名 + 状态两行，比网卡行矮一点，一屏能看更多热点。
pub const WIFI_ROW_H: f32 = 60.0;
/// WiFi 列表最多显示几个热点。真源在 [`crate::view::WIFI_ROWS`]：滚动窗口
/// 的计算也在那边，两处用同一个数才不会「选到了却画不出来」。
pub const WIFI_MAX_ROWS: usize = crate::view::WIFI_ROWS;
/// WiFi 密码表单顶部热点名行的高度。
pub const WIFI_HEAD_H: f32 = 48.0;
/// 列表滚动条的轨道宽度。
pub const SCROLL_W: f32 = 4.0;
/// 滚动条轨道与列表右缘之间的间距。
pub const SCROLL_PAD: f32 = 4.0;
/// 日历固定显示 6 行，避免翻月时高度跳动。
pub const CAL_ROWS: usize = 6;
/// 开始菜单网格的列数、行数与搜索结果可见行数。真源在 [`crate::view`]。
pub const START_COLS: usize = crate::view::START_COLS;
pub const START_ROWS: usize = crate::view::START_ROWS;
pub const START_VISIBLE_ROWS: usize = crate::view::START_VISIBLE_ROWS;
/// 开始菜单网格单元高度。
///
/// 比快捷设置的磁贴矮：网格单元只放「图标 + 一行名字」，没有状态值要显示。
/// 由网格区高度三等分推出来（280 - 2 × 12）/ 3 ≈ 85.3，不写成整数是
/// 为了让 3 行单元正好填满 [`START_BODY_H`]，换行间隔不会比行内间隔窄。
pub const START_TILE_H: f32 = (START_BODY_H - GAP * 2.0) / 3.0;
/// 开始菜单分区标题行高度（「已固定」/「搜索结果」）。
pub const START_HEAD_H: f32 = 28.0;
/// 开始菜单底栏高度：用户名与电源按钮。
pub const START_FOOTER_H: f32 = 52.0;
/// 开始菜单网格区高度。
///
/// 取 5 行结果的高度（5 × 56 = 280），网格按这个高度三等分，两种内容
/// 因此占同一块区域：敲字切到结果列表时面板高度不变，不必重建 layer。
pub const START_BODY_H: f32 = 280.0;
/// 底栏左侧用户名头像边长。
pub const START_AVATAR: f32 = 32.0;
/// 底栏右侧电源按钮边长。
pub const START_POWER: f32 = 36.0;

/// 表面顶部留给投影的边距。
///
/// 面板是从状态栏底下挂出来的浮层：顶缘贴着状态栏，两者之间只有那一档
/// 窗口间距，没有地方再让投影。表面顶缘就是面板本体顶缘，投影只往两侧和
/// 下面投，往上那一圈裁在表面之外，不会把本体往下推。
pub const SHADOW_TOP: f32 = 0.0;
/// 内容区左上角在表面里的横坐标：投影边距 + 外内边距。
pub const ORIGIN_X: f32 = SHADOW + PAD;
/// 内容区左上角在表面里的纵坐标：顶部投影边距 + 外内边距。
pub const ORIGIN_Y: f32 = SHADOW_TOP + PAD;
/// 内容区宽度。
pub const INNER: f32 = (WIDTH as f32) - PAD * 2.0;

/// 搜索框。
pub const fn search_rect() -> Rect {
    Rect::new(ORIGIN_X, ORIGIN_Y, INNER, SEARCH_H)
}

/// 表面宽度：面板本体 + 两侧投影边距。
pub const fn surface_width() -> u32 {
    WIDTH + (SHADOW * 2.0) as u32
}

/// 面板总高度（取整后给 layer 用）。
///
/// 列表类视图（启动器 / 剪贴板）的高度按「最多可见条数」算成常量，这样
/// 打字导致结果条数变化时表面尺寸不变，不必每敲一个键就重建 layer。
pub fn height(panel: &Panel) -> u32 {
    let content = match panel.view {
        View::Launcher | View::Clipboard => list_height(),
        View::Calendar => cal_height(),
        View::Quick => match (panel.power_menu, panel.wall_menu) {
            (true, _) => power_height(),
            (_, true) => wall_height(),
            _ => quick_height(),
        },
        View::Audio => audio_height(),
        View::Network => match panel.net_stage() {
            NetStage::Address => net_form_height(
                panel
                    .net_edit
                    .as_ref()
                    .map(|edit| edit.mode)
                    .unwrap_or(IpMode::Auto),
            ),
            NetStage::Password => wifi_form_height(),
            NetStage::Wifi => wifi_height(panel.wifi.len()),
            NetStage::Interfaces => net_height(panel.net.interfaces.len()),
        },
        View::Start => start_height(),
    };
    (SHADOW_TOP + SHADOW + PAD * 2.0 + content).ceil() as u32
}

fn list_height() -> f32 {
    SEARCH_H + GAP + VISIBLE_ROWS as f32 * ROW_H + FOOTER_H
}

fn cal_height() -> f32 {
    CAL_HEAD_H + CAL_WEEK_H + CAL_ROWS as f32 * CAL_CELL_H
}

fn audio_height() -> f32 {
    let rows = 2.0;
    rows * AUDIO_ROW_H + (rows - 1.0) * GAP + GAP + QUICK_NOTICE_H
}

fn quick_height() -> f32 {
    let rows = 2.0;
    rows * TILE_H + (rows - 1.0) * GAP + GAP + QUICK_NOTICE_H
}

/// 电源菜单高度：三行动作 + 说明行。
fn power_height() -> f32 {
    let rows = power_rows().len() as f32;
    rows * POWER_ROW_H + (rows - 1.0) * GAP + GAP + QUICK_NOTICE_H
}

/// 电源菜单的三行：锁屏、重启、关机。
pub fn power_rows() -> Vec<Rect> {
    (0..3)
        .map(|index| {
            Rect::new(
                ORIGIN_X,
                ORIGIN_Y + index as f32 * (POWER_ROW_H + GAP),
                INNER,
                POWER_ROW_H,
            )
        })
        .collect()
}

/// 电源菜单底部说明行。
pub fn power_notice() -> Rect {
    let rows = power_rows();
    let last = rows[rows.len() - 1];
    Rect::new(ORIGIN_X, last.bottom() + GAP, INNER, QUICK_NOTICE_H)
}

/// 壁纸菜单高度：一行一种风格 + 说明行。
fn wall_height() -> f32 {
    let rows = wall_rows(wall_row_count()).len() as f32;
    rows * WALL_ROW_H + (rows - 1.0) * GAP + GAP + QUICK_NOTICE_H
}

/// 壁纸菜单的行数：内置风格的总数。
///
/// 直接取 [`yl_core::wallgen::Style::ALL`] 的长度，新增风格时菜单与绘制
/// 一起跟着变长，不会出现「画廊里有九种、菜单只列八种」。
pub fn wall_row_count() -> usize {
    yl_core::wallgen::Style::ALL.len()
}

/// 壁纸菜单的行：一行一种内置风格，顺序与 `wallgen::Style::ALL` 一致。
pub fn wall_rows(count: usize) -> Vec<Rect> {
    (0..count)
        .map(|index| {
            Rect::new(
                ORIGIN_X,
                ORIGIN_Y + index as f32 * (WALL_ROW_H + GAP),
                INNER,
                WALL_ROW_H,
            )
        })
        .collect()
}

/// 壁纸菜单底部说明行。
pub fn wall_notice() -> Rect {
    let rows = wall_rows(wall_row_count());
    let last = rows[rows.len() - 1];
    Rect::new(ORIGIN_X, last.bottom() + GAP, INNER, QUICK_NOTICE_H)
}

/// 网络视图高度：`count` 块网卡的行 + 说明行。
///
/// 一块网卡都没有时仍留一行高度，空状态提示要画在里面。
fn net_height(count: usize) -> f32 {
    let rows = net_row_count(count) as f32;
    rows * NET_ROW_H + (rows - 1.0) * GAP + GAP + QUICK_NOTICE_H
}

/// 网络视图实际画几行：至少一行（空状态），最多 [`NET_MAX_ROWS`]。
pub fn net_row_count(count: usize) -> usize {
    count.clamp(1, NET_MAX_ROWS)
}

/// 网络视图的行矩形，按网卡数截断。
pub fn net_rows(count: usize) -> Vec<Rect> {
    (0..net_row_count(count))
        .map(|index| {
            Rect::new(
                ORIGIN_X,
                ORIGIN_Y + index as f32 * (NET_ROW_H + GAP),
                INNER,
                NET_ROW_H,
            )
        })
        .collect()
}

/// 网络视图底部说明行。
pub fn net_notice(count: usize) -> Rect {
    let rows = net_rows(count);
    let last = rows[rows.len() - 1];
    Rect::new(ORIGIN_X, last.bottom() + GAP, INNER, QUICK_NOTICE_H)
}

/// IP 设置页高度：信息卡片 + 分配方式分段 + 字段行 + 说明行。
///
/// 行数与 [`NetEdit::rows_for`] 一致（第一行是分配方式，占分段控件的位置），
/// 自动模式只有 DNS 两行，切分段时表面会变高，上层按新高度重建 layer。
fn net_form_height(mode: IpMode) -> f32 {
    let fields = (NetEdit::rows_for(mode).len() - 1) as f32;
    NET_HEAD_H
        + GAP
        + NET_SEG_H
        + GAP
        + fields * NET_FIELD_H
        + (fields - 1.0) * GAP
        + GAP
        + QUICK_NOTICE_H
}

/// IP 设置页顶部的网卡信息卡片。
pub fn net_form_head() -> Rect {
    Rect::new(ORIGIN_X, ORIGIN_Y, INNER, NET_HEAD_H)
}

/// 分配方式分段控件的整块矩形。
pub fn net_form_segment() -> Rect {
    Rect::new(ORIGIN_X, ORIGIN_Y + NET_HEAD_H + GAP, INNER, NET_SEG_H)
}

/// 分段控件里两段的矩形，左「自动」右「手动」。
///
/// 与 [`yl_ui::widget::segmented`] 内部的选中块算法一致：先在轨道内缩
/// 一档留白，再等分，文字因此永远落在高亮块正中。
pub fn net_segment_cells() -> [Rect; 2] {
    let inner = net_form_segment().shrink(yl_ui::widget::SEGMENT_PAD);
    [
        yl_ui::widget::segment_rect(inner, 0, 2),
        yl_ui::widget::segment_rect(inner, 1, 2),
    ]
}

/// IP 设置页每一行的矩形，下标与 [`NetEdit::rows`] 一一对应。
///
/// 第 0 行是分配方式，矩形就是分段控件本身；其余行是字段输入行。行号能
/// 直接对上，键盘上下切行与指针点选才能共用同一套下标。
pub fn net_form_rows(mode: IpMode) -> Vec<Rect> {
    let seg = net_form_segment();
    let first = seg.bottom() + GAP;
    NetEdit::rows_for(mode)
        .iter()
        .enumerate()
        .map(|(index, _)| match index {
            0 => seg,
            _ => Rect::new(
                ORIGIN_X,
                first + (index - 1) as f32 * (NET_FIELD_H + GAP),
                INNER,
                NET_FIELD_H,
            ),
        })
        .collect()
}

/// IP 设置页底部的说明行。
pub fn net_form_notice(mode: IpMode) -> Rect {
    let rows = net_form_rows(mode);
    let last = rows[rows.len() - 1];
    Rect::new(ORIGIN_X, last.bottom() + GAP, INNER, QUICK_NOTICE_H)
}

/// WiFi 列表高度：可见热点行 + 说明行。
///
/// 一个热点都没扫到时仍留一行，空状态提示画在里面。
fn wifi_height(count: usize) -> f32 {
    let rows = wifi_row_count(count) as f32;
    rows * WIFI_ROW_H + (rows - 1.0) * GAP + GAP + QUICK_NOTICE_H
}

/// WiFi 列表实际画几行：至少一行（空状态），最多 [`WIFI_MAX_ROWS`]。
pub fn wifi_row_count(count: usize) -> usize {
    count.clamp(1, WIFI_MAX_ROWS)
}

/// WiFi 列表的行矩形。
pub fn wifi_rows(count: usize) -> Vec<Rect> {
    (0..wifi_row_count(count))
        .map(|index| {
            Rect::new(
                ORIGIN_X,
                ORIGIN_Y + index as f32 * (WIFI_ROW_H + GAP),
                INNER,
                WIFI_ROW_H,
            )
        })
        .collect()
}

/// WiFi 列表底部的说明行。
pub fn wifi_notice(count: usize) -> Rect {
    let rows = wifi_rows(count);
    let last = rows[rows.len() - 1];
    Rect::new(ORIGIN_X, last.bottom() + GAP, INNER, QUICK_NOTICE_H)
}

/// WiFi 密码表单高度：热点名行 + 密码行 + 说明行。
fn wifi_form_height() -> f32 {
    WIFI_HEAD_H + GAP + NET_FIELD_H + GAP + QUICK_NOTICE_H
}

/// 密码表单顶部的热点名行。
pub fn wifi_form_head() -> Rect {
    Rect::new(ORIGIN_X, ORIGIN_Y, INNER, WIFI_HEAD_H)
}

/// 密码表单的输入行，只有一行。
pub fn wifi_form_rows() -> Vec<Rect> {
    vec![Rect::new(
        ORIGIN_X,
        ORIGIN_Y + WIFI_HEAD_H + GAP,
        INNER,
        NET_FIELD_H,
    )]
}

/// 密码表单底部的说明行。
pub fn wifi_form_notice() -> Rect {
    let rows = wifi_form_rows();
    let last = rows[rows.len() - 1];
    Rect::new(ORIGIN_X, last.bottom() + GAP, INNER, QUICK_NOTICE_H)
}

/// 结果行的矩形，按可见条数截断。
///
/// `scroll` 是浮点行偏移：滚轮可以停在两行之间，行也跟着挪半行，列表看起来
/// 才是连续滚动。半行状态下顶端会多露出半条被裁掉的行，因此多排一行，由
/// 绘制层按列表区裁掉露头的部分。
pub fn result_rows(count: usize, scroll: f32) -> Vec<Rect> {
    rows_at(ORIGIN_Y + SEARCH_H + GAP, count, scroll, VISIBLE_ROWS)
}

/// 从 `top` 起铺一串半行偏移的结果行，一屏最多 `visible` 行。
///
/// 启动器与开始菜单的搜索结果共用这套排布：`scroll` 是浮点行偏移，
/// 小数部分把整列往上推，露出来的下一行正好补满底部，滚动看起来是连续的。
fn rows_at(top: f32, count: usize, scroll: f32, visible: usize) -> Vec<Rect> {
    let scroll = scroll.max(0.0);
    let first = scroll.floor();
    let shift = scroll - first;
    let cap = match shift > 0.0 {
        true => visible + 1,
        false => visible,
    };
    let shown = (count as f32 - first).max(0.0).ceil() as usize;
    (0..shown.min(cap))
        .map(|index| {
            Rect::new(
                ORIGIN_X,
                top + index as f32 * ROW_H - shift * ROW_H,
                INNER,
                ROW_H,
            )
        })
        .collect()
}

/// 底部提示条，固定在面板底端。
pub fn footer_rect() -> Rect {
    let h = list_height();
    Rect::new(ORIGIN_X, ORIGIN_Y + h - FOOTER_H, INNER, FOOTER_H)
}

/// 列表区（搜索框之下、提示条之上），空状态与结果行都排在这块里。
pub fn empty_area() -> Rect {
    Rect::new(
        ORIGIN_X,
        ORIGIN_Y + SEARCH_H + GAP,
        INNER,
        VISIBLE_ROWS as f32 * ROW_H,
    )
}

/// 开始菜单的搜索框，钉在面板顶端。
pub fn start_search_rect() -> Rect {
    Rect::new(ORIGIN_X, ORIGIN_Y, INNER, SEARCH_H)
}

/// 开始菜单的分区标题（「已固定」或「搜索结果」）。
pub fn start_head_rect() -> Rect {
    Rect::new(ORIGIN_X, ORIGIN_Y + SEARCH_H + GAP, INNER, START_HEAD_H)
}

/// 开始菜单的网格 / 结果列表区。
///
/// 两种状态共用这一块：网格按行翻页，结果按行滚动，坐标原点一致，
/// 切换时只有内容变，面板边界不动。
pub fn start_body_rect() -> Rect {
    Rect::new(
        ORIGIN_X,
        ORIGIN_Y + SEARCH_H + GAP + START_HEAD_H + GAP,
        INNER,
        START_BODY_H,
    )
}

/// 开始菜单底栏：左边用户名，右边电源按钮。
pub fn start_footer_rect() -> Rect {
    let h = start_height();
    Rect::new(
        ORIGIN_X,
        ORIGIN_Y + h - START_FOOTER_H,
        INNER,
        START_FOOTER_H,
    )
}

/// 底栏左侧的头像。
pub fn start_avatar_rect() -> Rect {
    let footer = start_footer_rect();
    Rect::new(
        footer.x,
        footer.center_y() - START_AVATAR * 0.5,
        START_AVATAR,
        START_AVATAR,
    )
}

/// 底栏右侧的电源按钮。
pub fn start_power_rect() -> Rect {
    let footer = start_footer_rect();
    Rect::new(
        footer.right() - START_POWER,
        footer.center_y() - START_POWER * 0.5,
        START_POWER,
        START_POWER,
    )
}

/// 开始菜单网格单元宽度：内容区按列数均分，扣掉列间间隔。
pub fn start_tile_width() -> f32 {
    (INNER - GAP * (START_COLS - 1) as f32) / START_COLS as f32
}

/// 开始菜单的固定应用网格。
///
/// 与结果行同一套半行偏移做法：`page` 的小数部分把整片网格往上推，露出
/// 下一行，滚轮因此是连续滑动而不是整页跳转。
pub fn start_tiles(count: usize, page: f32) -> Vec<Rect> {
    let page = page.max(0.0);
    let first = page.floor();
    let shift = page - first;
    let cap = match shift > 0.0 {
        true => START_ROWS + 1,
        false => START_ROWS,
    };
    let skipped = first as usize * START_COLS;
    let shown = (count as f32 - skipped as f32).max(0.0).ceil() as usize;
    let top = start_body_rect().y;
    let width = start_tile_width();
    (0..shown.min(cap * START_COLS))
        .map(|index| {
            let row = index / START_COLS;
            let col = index % START_COLS;
            Rect::new(
                ORIGIN_X + col as f32 * (width + GAP),
                top + row as f32 * (START_TILE_H + GAP)
                    - shift * (START_TILE_H + GAP),
                width,
                START_TILE_H,
            )
        })
        .collect()
}

/// 开始菜单的搜索结果行。
pub fn start_rows(count: usize, scroll: f32) -> Vec<Rect> {
    rows_at(start_body_rect().y, count, scroll, START_VISIBLE_ROWS)
}

/// 开始菜单电源菜单的行高：与网格单元同高。
///
/// 两者都把网格区三等分，所以切到电源菜单时每一行都落在原来某一行
/// 网格的位置上，视觉上像「同一块区域换了内容」。
pub const START_POWER_ROW_H: f32 = START_TILE_H;

/// 开始菜单电源菜单的三行。
pub fn start_power_rows() -> Vec<Rect> {
    let top = start_body_rect().y;
    (0..3)
        .map(|index| {
            Rect::new(
                ORIGIN_X,
                top + index as f32 * (START_POWER_ROW_H + GAP),
                INNER,
                START_POWER_ROW_H,
            )
        })
        .collect()
}

/// 开始菜单的内容高度：搜索框 + 标题 + 网格 + 底栏，全部固定。
fn start_height() -> f32 {
    SEARCH_H + GAP + START_HEAD_H + GAP + START_BODY_H + GAP + START_FOOTER_H
}

/// 结果行为了避开滚动条要向右缩进多少；不出现滚动条时为 0。
///
/// 行底色原来铺满整个内容宽度，滑块压在底色右端上会糊成一条，看不出哪里
/// 是行、哪里是滚动条；让出这一条之后两者各占各的位置。
pub fn scroll_gutter(total: usize) -> f32 {
    scroll_gutter_for(total, VISIBLE_ROWS)
}

/// 按「总条数 / 可见行数」算滚动条让位宽度。
///
/// 启动器和 WiFi 列表的可见行数不同，让位宽度必须各算各的：拿启动器的
/// 7 行去判 WiFi 的 5 行，热点多于 5 个时就会漏掉让位，滑块压到行底色上。
pub fn scroll_gutter_for(total: usize, visible: usize) -> f32 {
    match total > visible {
        true => SCROLL_W + SCROLL_PAD * 2.0,
        false => 0.0,
    }
}

/// WiFi 列表的滚动条让位宽度。
pub fn wifi_scroll_gutter(total: usize) -> f32 {
    scroll_gutter_for(total, WIFI_MAX_ROWS)
}

/// WiFi 列表的行区（可见行拼成的整块），滚动条就画在这块里。
pub fn wifi_area(count: usize) -> Rect {
    let rows = wifi_rows(count);
    let first = rows[0];
    let last = rows[rows.len() - 1];
    Rect::new(first.x, first.y, first.w, last.bottom() - first.y)
}

/// 快捷设置磁贴。
pub fn tiles() -> Vec<Rect> {
    let tile_w = (INNER - (TILE_COLS as f32 - 1.0) * GAP) / TILE_COLS as f32;
    let top = ORIGIN_Y;
    let mut out = Vec::with_capacity(TILE_COLS * 2);
    for row in 0..2 {
        for col in 0..TILE_COLS {
            out.push(Rect::new(
                ORIGIN_X + col as f32 * (tile_w + GAP),
                top + row as f32 * (TILE_H + GAP),
                tile_w,
                TILE_H,
            ));
        }
    }
    out
}

/// 快捷设置底部说明行：磁贴下方那一行，显示动作结果或磁贴用途。
pub fn quick_notice() -> Rect {
    let tiles = tiles();
    let last = tiles[tiles.len() - 1];
    Rect::new(ORIGIN_X, last.bottom() + GAP, INNER, QUICK_NOTICE_H)
}

/// 音量视图的两行：输出在前，麦克风在后。
pub fn audio_rows() -> Vec<Rect> {
    (0..2)
        .map(|index| {
            Rect::new(
                ORIGIN_X,
                ORIGIN_Y + index as f32 * (AUDIO_ROW_H + GAP),
                INNER,
                AUDIO_ROW_H,
            )
        })
        .collect()
}

/// 音量行左侧的静音按钮，行内垂直居中。
pub fn audio_mute(index: usize) -> Rect {
    let row = audio_rows()[index.min(1)];
    let size = AUDIO_MUTE;
    Rect::new(row.x, row.center_y() - size * 0.5, size, size)
}

/// 音量行的滑块轨道：静音按钮右侧到百分比文字左侧。
///
/// 点击轨道按横坐标直接跳到对应音量，所以这里的宽度必须是「可点的有效
/// 宽度」，而不是画出来的圆角高度。
pub fn audio_track(index: usize) -> Rect {
    let row = audio_rows()[index.min(1)];
    let mute = audio_mute(index);
    let x = mute.right() + AUDIO_GAP;
    let w = (row.right() - AUDIO_VALUE_W - x).max(0.0);
    Rect::new(x, row.center_y() - AUDIO_TRACK_H * 0.5, w, AUDIO_TRACK_H)
}

/// 音量行右侧的百分比文字区。
pub fn audio_value(index: usize) -> Rect {
    let row = audio_rows()[index.min(1)];
    let h = 24.0;
    Rect::new(
        row.right() - AUDIO_VALUE_W,
        row.center_y() - h * 0.5,
        AUDIO_VALUE_W,
        h,
    )
}

/// 音量视图的说明行：两行滑块下方。
pub fn audio_notice() -> Rect {
    let rows = audio_rows();
    let last = rows[rows.len() - 1];
    Rect::new(ORIGIN_X, last.bottom() + GAP, INNER, QUICK_NOTICE_H)
}

/// 日历标题区（含左右翻页按钮）。
pub fn cal_head() -> Rect {
    Rect::new(ORIGIN_X, ORIGIN_Y, INNER, CAL_HEAD_H)
}

/// 翻页按钮：标题区右端的两个方块。
pub fn cal_buttons() -> (Rect, Rect) {
    let head = cal_head();
    let size = CAL_BUTTON;
    let y = head.center_y() - size * 0.5;
    let prev = Rect::new(head.right() - size * 2.0 - GAP, y, size, size);
    let next = Rect::new(head.right() - size, y, size, size);
    (prev, next)
}

/// 星期标题行的七个单元。
pub fn cal_weekdays() -> Vec<(Rect, &'static str)> {
    let cell = INNER / 7.0;
    let top = ORIGIN_Y + CAL_HEAD_H;
    WEEKDAYS
        .iter()
        .enumerate()
        .map(|(index, name)| {
            (
                Rect::new(
                    ORIGIN_X + index as f32 * cell,
                    top,
                    cell,
                    CAL_WEEK_H,
                ),
                *name,
            )
        })
        .collect()
}

/// 日历格子：`None` 表示该格为空（月初/月末留白）。
///
/// 返回 `(矩形, 日号)`，日号从 1 起。
pub fn cal_cells(month: YearMonth) -> Vec<(Rect, u32)> {
    let cell_w = INNER / 7.0;
    let top = ORIGIN_Y + CAL_HEAD_H + CAL_WEEK_H;
    let first = month.first_weekday() as usize;
    let days = month.days();
    let mut out = Vec::with_capacity(CAL_ROWS * 7);
    for index in 0..CAL_ROWS * 7 {
        let row = index / 7;
        let col = index % 7;
        let rect = Rect::new(
            ORIGIN_X + col as f32 * cell_w,
            top + row as f32 * CAL_CELL_H,
            cell_w,
            CAL_CELL_H,
        );
        if index < first || index >= first + days as usize {
            continue;
        }
        out.push((rect, (index - first + 1) as u32));
    }
    out
}

/// 结果行内容区里字母头像的位置（内容区由控件层的左右内边距给出）。
pub fn row_avatar(content: Rect) -> Rect {
    let size = ROW_AVATAR;
    Rect::new(content.x, content.center_y() - size * 0.5, size, size)
}

/// 结果行内容区里文字起始的横坐标。
pub fn row_text_x(content: Rect) -> f32 {
    row_avatar(content).right() + ROW_TEXT_GAP
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_grid_fills_the_body_exactly() {
        // 3 行单元 + 2 个行间隔必须正好填满网格区，多出来的部分会挤到
        // 底栏上方的留白里，看起来行距忽宽忽窄。
        let body = start_body_rect();
        let tiles = start_tiles(START_COLS * START_ROWS, 0.0);
        let last = tiles[tiles.len() - 1];
        assert!((last.bottom() - body.bottom()).abs() < 0.01);

        // 电源菜单与网格共用同一块区域，行高也要对齐。
        let rows = start_power_rows();
        assert!((rows[rows.len() - 1].bottom() - body.bottom()).abs() < 0.01);
    }

    #[test]
    fn list_height_is_constant() {
        // 结果条数变化不应该改变面板高度，否则每敲一个键都要重建 layer
        let mut panel = Panel::new(0);
        panel.show(View::Launcher);
        let empty = height(&panel);
        panel.hits = crate::view::filter(&[], "");
        assert_eq!(height(&panel), empty);
    }

    #[test]
    fn clipboard_uses_the_same_list_height() {
        let mut panel = Panel::new(0);
        panel.show(View::Launcher);
        let launcher = height(&panel);
        panel.show(View::Clipboard);
        assert_eq!(height(&panel), launcher);
        panel.clipboard.set_entries(vec!["a".into(); 50]);
        assert_eq!(height(&panel), launcher);
    }

    #[test]
    fn visible_rows_are_capped() {
        let rows = result_rows(20, 0.0);
        assert_eq!(rows.len(), VISIBLE_ROWS);
    }

    #[test]
    fn rows_do_not_overlap() {
        let rows = result_rows(5, 0.0);
        for pair in rows.windows(2) {
            assert!((pair[1].y - (pair[0].y + pair[0].h)).abs() < 0.01);
        }
    }

    #[test]
    fn half_row_scroll_shifts_the_list_and_spares_one_more_row() {
        // 停在两行之间时整列上移半行，首尾各露半条，所以要多排一行。
        let top = result_rows(20, 0.0)[0];
        let rows = result_rows(20, 0.5);
        assert_eq!(rows.len(), VISIBLE_ROWS + 1);
        assert!((rows[0].y - (top.y - ROW_H * 0.5)).abs() < 0.01);
    }

    #[test]
    fn scroll_gutter_only_when_list_overflows() {
        // 不出现滚动条时行占满宽度；超出时让出一条，且够放轨道与间距。
        assert_eq!(scroll_gutter(VISIBLE_ROWS), 0.0);
        assert_eq!(
            scroll_gutter(VISIBLE_ROWS + 1),
            SCROLL_W + SCROLL_PAD * 2.0
        );
        assert!(scroll_gutter(VISIBLE_ROWS + 1) > SCROLL_W + SCROLL_PAD);
    }

    #[test]
    fn tiles_fit_inside_panel() {
        for tile in tiles() {
            assert!(tile.x >= ORIGIN_X - 0.01);
            assert!(tile.right() <= SHADOW + WIDTH as f32 - PAD + 0.01);
        }
    }

    #[test]
    fn calendar_grid_has_days_and_blank_cells() {
        let month = YearMonth::new(2026, 12);
        let cells = cal_cells(month);
        assert_eq!(cells.len(), 31);
        // 2026-12-01 是周二，所以第一个格子落在第 2 列
        assert_eq!(cells[0].1, 1);
        let first = &cells[0].0;
        let weekdays = cal_weekdays();
        assert!((first.x - weekdays[1].0.x).abs() < 0.01);
    }

    #[test]
    fn calendar_height_is_fixed() {
        let mut panel = Panel::new(0);
        panel.show(View::Calendar);
        let jan = cal_height();
        panel.month = YearMonth::new(2026, 2);
        assert_eq!(cal_height(), jan);
    }

    #[test]
    fn power_menu_rows_fit_and_notice_sits_below() {
        let rows = power_rows();
        assert_eq!(rows.len(), 3);
        for row in &rows {
            assert!(row.x >= ORIGIN_X - 0.01);
            assert!(row.right() <= SHADOW + WIDTH as f32 - PAD + 0.01);
        }
        let notice = power_notice();
        assert!(notice.y >= rows[2].bottom() + GAP - 0.01);
        // 菜单比磁贴版矮，展开 / 收起时表面高度确实会变（触发重建）。
        let mut panel = Panel::new(0);
        panel.show(View::Quick);
        let tiles_h = height(&panel);
        panel.power_menu = true;
        let menu_h = height(&panel);
        assert!(menu_h < tiles_h, "{menu_h} 应小于磁贴版 {tiles_h}");
        assert!(power_height() >= notice.bottom() - ORIGIN_Y);
    }

    #[test]
    fn quick_notice_sits_below_tiles() {
        let tiles = tiles();
        let last = tiles[tiles.len() - 1];
        let notice = quick_notice();
        assert!(notice.y >= last.bottom());
        assert!(notice.right() <= SHADOW + WIDTH as f32 - PAD + 0.01);
        assert!(quick_height() >= notice.bottom() - ORIGIN_Y);
    }

    #[test]
    fn audio_tracks_clear_the_mute_and_value() {
        for index in 0..2 {
            let track = audio_track(index);
            assert!(track.x >= audio_mute(index).right());
            assert!(track.right() <= audio_value(index).x + 0.01);
            assert!(track.w > 100.0);
        }
    }

    #[test]
    fn audio_rows_do_not_overlap() {
        let rows = audio_rows();
        assert_eq!(rows.len(), 2);
        assert!(rows[1].y >= rows[0].bottom());
    }

    #[test]
    fn height_is_view_dependent() {
        let mut panel = Panel::new(0);
        panel.show(View::Quick);
        let quick = height(&panel);
        panel.show(View::Calendar);
        let calendar = height(&panel);
        assert_ne!(quick, calendar);
        assert!(quick > 0 && calendar > 0);
    }

    #[test]
    fn wifi_rows_are_capped_and_never_overlap() {
        assert_eq!(wifi_rows(0).len(), 1);
        assert_eq!(wifi_rows(WIFI_MAX_ROWS + 3).len(), WIFI_MAX_ROWS);
        let rows = wifi_rows(WIFI_MAX_ROWS);
        for pair in rows.windows(2) {
            assert!(pair[1].y >= pair[0].bottom());
        }
        // 说明行必须落在最后一行之下，且不超出面板底边。
        let notice = wifi_notice(WIFI_MAX_ROWS);
        assert!(notice.y >= rows[rows.len() - 1].bottom());
        assert!(wifi_height(WIFI_MAX_ROWS) >= notice.bottom() - ORIGIN_Y);
    }

    #[test]
    fn wifi_form_rows_sit_below_the_head() {
        let head = wifi_form_head();
        let rows = wifi_form_rows();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].y >= head.bottom());
        let notice = wifi_form_notice();
        assert!(notice.y >= rows[0].bottom());
        assert!(wifi_form_height() >= notice.bottom() - ORIGIN_Y);
    }

    #[test]
    fn wifi_scroll_gutter_uses_its_own_visible_rows() {
        // 启动器一屏 6 行、WiFi 一屏 5 行：6 个热点在 WiFi 里已经放不下，
        // 必须出现滚动条并让位；拿启动器的 6 行去判就会漏掉这一条。
        assert_eq!(wifi_scroll_gutter(WIFI_MAX_ROWS), 0.0);
        assert!(wifi_scroll_gutter(VISIBLE_ROWS) > 0.0);
        assert_eq!(
            wifi_scroll_gutter(WIFI_MAX_ROWS + 1),
            SCROLL_W + SCROLL_PAD * 2.0
        );
    }

    #[test]
    fn wifi_area_covers_every_visible_row() {
        let rows = wifi_rows(WIFI_MAX_ROWS);
        let area = wifi_area(WIFI_MAX_ROWS);
        assert!(area.y <= rows[0].y + 0.01);
        assert!(area.bottom() >= rows[rows.len() - 1].bottom() - 0.01);
        // 滑块画在行区右缘，行区不能比行更宽，否则会越到面板外。
        assert!(area.w <= rows[0].w + 0.01);
    }

    #[test]
    fn net_form_rows_line_up_with_the_edit_rows() {
        // 指针点选直接拿行号去 `NetEdit::select`，两边行数或顺序错位就会
        // 点第 3 行却把光标挪到别的字段上。
        for mode in [IpMode::Auto, IpMode::Manual] {
            let rows = net_form_rows(mode);
            assert_eq!(rows.len(), NetEdit::rows_for(mode).len());
            // 第 0 行就是分段控件本身，两者必须重合。
            assert_eq!(rows[0], net_form_segment());
            let head = net_form_head();
            assert!(rows[0].y >= head.bottom());
            let notice = net_form_notice(mode);
            assert!(notice.y >= rows[rows.len() - 1].bottom());
        }
    }

    #[test]
    fn network_stages_have_distinct_heights() {
        let mut panel = Panel::new(0);
        panel.show(View::Network);
        let list = height(&panel);
        panel.wifi_iface = Some(0);
        let wifi = height(&panel);
        panel.wifi_edit = Some(crate::view::WifiEdit::new(0, "home"));
        let password = height(&panel);
        panel.net_edit = Some(NetEdit::new(
            0,
            &crate::net::IpSettings::default(),
            None,
            None,
        ));
        let address = height(&panel);
        // 三层视图的内容不同，高度必须跟着变，否则上层不会重建 layer。
        assert_ne!(list, wifi);
        assert_ne!(wifi, password);
        assert_ne!(password, address);
    }

    #[test]
    fn manual_mode_makes_the_form_taller_than_auto() {
        let mut panel = Panel::new(0);
        panel.show(View::Network);
        panel.net_edit = Some(NetEdit::new(
            0,
            &crate::net::IpSettings::default(),
            None,
            None,
        ));
        let auto = height(&panel);
        if let Some(edit) = panel.net_edit.as_mut() {
            edit.set_mode(IpMode::Manual);
        }
        let manual = height(&panel);
        // 手动模式多出地址、前缀、网关三行，切分段时表面必须变高。
        assert!(manual > auto, "手动 {manual} 应高于自动 {auto}");
    }
}
