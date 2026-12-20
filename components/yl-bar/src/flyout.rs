//! 应用托盘浮层：点一下状态栏上的折叠箭头才弹出来的「隐藏图标」面板。
//!
//! 浮层是状态栏进程自己的第二个 layer 表面，而不是复用 `yl-panel` 的浮层：
//! 托盘图标本来就在本进程的 `tray` 模块里，交给面板就得再开一条数据通道、
//! 把像素图跨进程传一遍，换来的只有延迟和「面板里的图标过期」这类问题。
//!
//! 尺寸与格子位置都是纯计算，可以脱离 Wayland 单测：一格放一个图标，
//! 一行最多 [`COLS`] 个，超出的往下换行，最后一行不满时居中。
//!
//! 收起按 M3 菜单语义来：浮层一出现就独占键盘，于是收起只有三条确定的
//! 路径——点状态栏上的箭头切回、点浮层以外的窗口（`FocusLost`）、按 Esc。
//! 指针挪开不收起，也没有任何倒计时：M3 菜单只在「点别处」或 Esc 时关闭，
//! 鼠标飘走照旧留着，否则「想去点浮层里另一个图标」的人会被误伤。

use std::time::Instant;

use yl_ui::geom::Rect;
use yl_ui::{FeedbackSet, Frame, MenuTransition, MotionSpec};
use yl_wayland::{App, LayerOptions, SurfaceId};

/// 单个图标格的边长。
pub const CELL: f32 = 40.0;
/// 格子之间的间隙。
pub const GAP: f32 = 4.0;
/// 浮层四周的内边距。
pub const PAD: f32 = 10.0;
/// 一行最多放几个图标。
pub const COLS: usize = 4;
/// 格子里图标的边长：与状态栏上的图标同尺寸，视觉上是一套东西。
pub const ICON: f32 = 16.0;
/// 浮层与状态栏底边之间的留白。
const GAP_BELOW_BAR: i32 = 4;

/// 一个图标都没有时浮层里显示的话。
pub const EMPTY_TEXT: &str = "暂无托盘应用";

/// 一个图标都没有时的浮层尺寸：留出一行字的高度。
///
/// 折叠箭头是常驻的，所以总会有
/// 「点开了但还没有应用注册」的时候；这时给一句话，而不是一个空浮层。
pub const EMPTY_SIZE: (u32, u32) = (PAD as u32 * 2 + 116, PAD as u32 * 2 + 24);

/// 浮层尺寸（像素），由图标个数算出。
pub fn size(count: usize) -> (u32, u32) {
    if count == 0 {
        return EMPTY_SIZE;
    }
    let (cols, rows) = shape(count);
    let width = PAD * 2.0 + cols as f32 * CELL + (cols - 1) as f32 * GAP;
    let height = PAD * 2.0 + rows as f32 * CELL + (rows - 1) as f32 * GAP;
    (width.round() as u32, height.round() as u32)
}

/// 每个图标格的矩形（相对浮层左上角）。
pub fn cells(count: usize) -> Vec<Rect> {
    if count == 0 {
        return Vec::new();
    }
    let (cols, _) = shape(count);
    (0..count)
        .map(|index| {
            let col = index % cols;
            let row = index / cols;
            // 最后一行可能不满，居中摆而不是挤在左边：浮层宽度按整行算，
            // 靠左会留下一条空荡荡的右边，看着像少画了几个图标。
            let in_row = (count - row * cols).min(cols);
            let shift = (cols - in_row) as f32 * (CELL + GAP) * 0.5;
            Rect::new(
                PAD + col as f32 * (CELL + GAP) + shift,
                PAD + row as f32 * (CELL + GAP),
                CELL,
                CELL,
            )
        })
        .collect()
}

/// 命中的格子下标。
pub fn hit(cells: &[Rect], x: f32, y: f32) -> Option<usize> {
    cells.iter().position(|cell| cell.contains(x, y))
}

/// 行列数：少于一行时按实际个数收窄，不留空列。
fn shape(count: usize) -> (usize, usize) {
    let cols = count.clamp(1, COLS);
    (cols, count.div_ceil(cols).max(1))
}

/// 浮层与状态栏底边之间的距离。
pub fn margin_top(bar_top: u32, bar_height: u32) -> i32 {
    bar_top as i32 + bar_height as i32 + GAP_BELOW_BAR
}

/// 一个已经建好表面的浮层。
pub struct Flyout {
    /// 浮层自己的 layer 表面；`0` 只出现在建表面之前。
    pub surface: SurfaceId,
    pub size: (u32, u32),
    pub cells: Vec<Rect>,
    /// 浮层上要显示的图标在托盘快照里的下标。
    ///
    /// 存的是原始下标而不是格子序号：点击时要拿它去 `tray.activate`，
    /// 少一层换算就少一次「点第 2 个却激活了第 3 个」的机会。
    pub visible: Vec<usize>,
    pub frame: Option<Frame>,
    /// 指针停在哪个格子上。
    pub hover: Option<usize>,
    /// 按在哪个格子上；松开时与悬停一致才算一次点击。
    pub press: Option<usize>,
    /// 浮层当前是否握着键盘焦点。
    ///
    /// 与 `yl-panel` 同一套状态机：浮层一出现就独占键盘，于是「焦点被拿走」
    /// 只可能是用户点了别的窗口；而还没拿到焦点时收到的 `FocusLost` 只是
    /// 合成器在映射阶段的重分配噪声。
    pub focused: bool,
    /// 出现 / 收起动画：M3 菜单弹层那一套，缩放与不透明度各走一条弹簧。
    ///
    /// 变换只发生在合成这一层：格子矩形一个像素都不动，于是动画期间指针
    /// 仍落在看到的那一格上——只要命中测试按同样的逆变换修正坐标即可。
    menu: MenuTransition,
    feedback: FeedbackSet,
}

impl Flyout {
    /// 悬停的格子变了才返回 `true`，避免每次移动都重画。
    pub fn set_hover(&mut self, hover: Option<usize>) -> bool {
        if self.hover == hover {
            return false;
        }
        self.hover = hover;
        true
    }

    /// 记录按下的格子。
    pub fn set_press(&mut self, press: Option<usize>) -> bool {
        if self.press == press {
            return false;
        }
        self.press = press;
        true
    }

    /// 指针在浮层里移动：只更新悬停的格子，不收起。
    ///
    /// 指针停在格子之间的缝隙或内边距上时命中不到任何格子，那也只是悬停
    /// 变成 `None`，浮层照旧留着。
    pub fn on_motion(&mut self, cell: Option<usize>) -> bool {
        self.set_hover(cell)
    }

    /// 指针离开浮层：清掉悬停与按下，不收起。
    ///
    /// 与 `yl-panel` 一样，指针挪开不是收起理由：用户可能只是从图标挪到
    /// 内边距上，或者去够状态栏上的箭头准备再点一次。
    pub fn on_leave(&mut self) -> bool {
        let hover = self.set_hover(None);
        let press = self.set_press(None);
        hover | press
    }

    /// 浮层自己是否还有动画要推进：主循环据此决定要不要按帧醒着。
    pub fn is_animating(&self) -> bool {
        self.menu.is_animating() || self.feedback.is_animating()
    }

    /// 当前不透明度，绘制层直接拿去合成。
    pub fn alpha(&self) -> f32 {
        self.menu.alpha()
    }

    /// 当前缩放，绘制层直接拿去合成。
    pub fn scale(&self) -> f32 {
        self.menu.scale()
    }

    /// 变换原点（浮层表面坐标）。
    pub fn origin(&self) -> (f32, f32) {
        self.menu.origin()
    }

    /// 屏幕上的指针坐标换回浮层的逻辑坐标。
    ///
    /// 展开期间整块绕贴靠角按 `0.8 → 1` 缩放，指针坐标按同一原点做逆变换，
    /// 逻辑坐标就与静止时一致；格子位置因此完全不用跟着动画改，也不会点错
    /// 格子。停稳后缩放本来就是 1，这里只在动画期间修正。
    pub fn local_point(&self, x: f32, y: f32) -> (f32, f32) {
        self.menu.local_point(x, y)
    }

    /// 开始收起；表面要留到 [`Flyout::is_gone`] 为真才销毁。
    pub fn close(&mut self) {
        self.menu.close();
    }

    /// 退场中途又被点了回来：把弹层重新长开。
    pub fn reopen(&mut self) {
        self.menu.open();
    }

    /// 正在退场。
    pub fn is_closing(&self) -> bool {
        self.menu.is_closing()
    }

    /// 退场跑完了，表面可以销毁。
    pub fn is_gone(&self) -> bool {
        self.menu.is_gone()
    }

    /// 推进一帧反馈动画，返回是否还有动画在跑。
    pub fn sync(&mut self, now: Instant) -> bool {
        let menu = self.menu.sync(now);
        let feedback =
            self.feedback
                .sync(self.cells.len(), self.hover, self.press, now);
        feedback || menu
    }

    /// 第 `index` 格的反馈进度。
    pub fn feedback(&self, index: usize) -> yl_ui::Feedback {
        self.feedback.get(index)
    }
}

impl Flyout {
    /// 只算几何与状态，不建表面：几何可以脱离 Wayland 单测，
    /// 建表面这一步留给 [`open`]。
    fn state(visible: Vec<usize>, spec: MotionSpec) -> Self {
        let size = size(visible.len());
        // 浮层贴在状态栏右端的箭头下面，离锚点最近的是右上角：M3 的变换
        // 原点就落在那里，浮层看起来是从箭头底下长出来的。
        let mut menu = MenuTransition::new(spec, (size.0 as f32, 0.0));
        // 浮层一建出来就是要展开的，弹层从收起态开始长大。
        menu.open();
        Flyout {
            surface: 0,
            size,
            cells: cells(visible.len()),
            visible,
            frame: None,
            hover: None,
            press: None,
            focused: false,
            menu,
            feedback: FeedbackSet::new(spec),
        }
    }
}

/// 建好浮层表面并挂到状态栏下方；`visible` 是这一帧要显示的图标下标。
///
/// 建表面失败不该影响状态栏：调用方照常画状态栏，只是没有浮层可展开。
pub fn open(
    app: &mut App,
    margin_top: i32,
    margin_right: i32,
    visible: Vec<usize>,
    spec: MotionSpec,
) -> Result<Flyout, String> {
    let mut flyout = Flyout::state(visible, spec);
    let options = LayerOptions::tray_flyout(
        flyout.size.0,
        flyout.size.1,
        margin_right,
        margin_top,
    );
    flyout.surface = app
        .create_layer(&options)
        .map_err(|error| error.to_string())?;
    Ok(flyout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_icon_uses_one_cell() {
        let (width, height) = size(1);
        assert_eq!(width as f32, PAD * 2.0 + CELL);
        assert_eq!(height as f32, PAD * 2.0 + CELL);
        assert_eq!(cells(1).len(), 1);
    }

    #[test]
    fn four_icons_fit_one_row() {
        let (width, height) = size(4);
        assert_eq!(width as f32, PAD * 2.0 + CELL * 4.0 + GAP * 3.0);
        assert_eq!(height as f32, PAD * 2.0 + CELL);
        for (index, cell) in cells(4).iter().enumerate() {
            assert_eq!(cell.y, PAD, "第 {index} 格换行了");
            assert_eq!(
                cell.x,
                PAD + index as f32 * (CELL + GAP),
                "第 {index} 格横向位置不对"
            );
        }
    }

    #[test]
    fn extra_icons_wrap_and_last_row_centers() {
        let cells = cells(6);
        assert_eq!(cells.len(), 6);
        assert_eq!(cells[4].y, PAD + CELL + GAP, "第 5 个没有换行");
        // 第二行只有两个，相对整行宽度居中。
        let shift = (COLS - 2) as f32 * (CELL + GAP) * 0.5;
        assert_eq!(cells[4].x, PAD + shift);
        assert_eq!(cells[5].x, PAD + shift + CELL + GAP);
    }

    #[test]
    fn cells_stay_inside_the_surface() {
        for count in 1..=9 {
            let (width, height) = size(count);
            for cell in cells(count) {
                assert!(cell.x >= PAD);
                assert!(cell.y >= PAD);
                assert!(
                    cell.right() <= width as f32,
                    "{count} 个图标时格子越过右边界"
                );
                assert!(
                    cell.bottom() <= height as f32,
                    "{count} 个图标时格子越过下边界"
                );
            }
        }
    }

    #[test]
    fn hit_maps_position_to_cell() {
        let cells = cells(3);
        assert_eq!(
            hit(&cells, cells[0].center_x(), cells[0].center_y()),
            Some(0)
        );
        assert_eq!(
            hit(&cells, cells[2].center_x(), cells[2].center_y()),
            Some(2)
        );
        // 内边距里没有格子，命中空白应当收起浮层。
        assert_eq!(hit(&cells, PAD * 0.5, PAD * 0.5), None);
    }

    #[test]
    fn pointer_leave_only_clears_hover() {
        let mut flyout = Flyout::state(vec![0, 1], MotionSpec::still());
        flyout.set_hover(Some(1));
        assert!(flyout.on_leave());
        assert_eq!(flyout.hover, None);
        // 指针回来照常高亮，浮层本身一直留着。
        assert!(flyout.set_hover(Some(1)));
        assert_eq!(flyout.hover, Some(1));
    }

    #[test]
    fn focus_arrives_only_after_the_surface_is_mapped() {
        let mut flyout = Flyout::state(vec![0, 1], MotionSpec::still());
        assert!(!flyout.focused, "刚建好的浮层还没拿到键盘焦点");
        flyout.focused = true;
        assert!(flyout.focused);
    }

    #[test]
    fn no_icons_gets_one_line_of_text() {
        assert_eq!(size(0), EMPTY_SIZE);
        assert!(cells(0).is_empty());
        assert_eq!(hit(&cells(0), 1.0, 1.0), None);
    }

    #[test]
    fn flyout_paints_glass_and_one_icon_per_cell() {
        use crate::tray::Icon;
        use yl_ui::config::load_bar;
        use yl_ui::{TextEngine, Tokens};

        let bar = load_bar();
        let tokens = Tokens::from_bar(&bar.colors);
        let (width, height) = size(2);
        let mut frame =
            Frame::new(width, height, tokens, TextEngine::new("mono", "mono"));
        let state = Flyout::state(vec![0, 1], MotionSpec::still());
        let icons = vec![
            Icon {
                title: String::from("a"),
                pixmap: None,
            },
            Icon {
                title: String::from("b"),
                pixmap: None,
            },
        ];
        crate::paint::draw_flyout(&mut frame, &bar, &state, &icons);

        // 浮层铺满整块表面，四个角是圆角，必须透出下层，不能糊成一块方砖。
        assert_eq!(frame.canvas.pixel(0, 0)[3], 0);
        assert!(frame.canvas.pixel(width / 2, height / 2)[3] > 0);
        for (index, cell) in state.cells.iter().enumerate() {
            let pixel = frame
                .canvas
                .pixel(cell.center_x() as u32, cell.center_y() as u32);
            assert!(pixel[3] > 0, "第 {index} 格里必须有图标");
        }
    }

    #[test]
    fn moving_inside_the_padding_keeps_the_flyout_open() {
        let mut flyout = Flyout::state(vec![0, 1], MotionSpec::still());
        flyout.on_motion(Some(0));
        assert!(flyout.on_leave());
        // 回到内边距上：命中不到格子，但仍然在浮层表面里。
        assert!(!flyout.on_motion(None));
        assert_eq!(flyout.hover, None);
    }

    #[test]
    fn hover_and_press_share_the_cell_grid() {
        let mut flyout = Flyout::state(vec![0, 1, 2], MotionSpec::still());
        assert!(flyout.set_hover(Some(1)));
        assert!(!flyout.set_hover(Some(1)));
        assert!(flyout.set_press(Some(1)));
        assert!(!flyout.sync(Instant::now()));
        assert_eq!(flyout.feedback(1).hover, 1.0);
        assert_eq!(flyout.feedback(1).press, 1.0);
        assert_eq!(flyout.feedback(0).hover, 0.0);
    }

    #[test]
    fn entrance_grows_in_then_goes_back_to_idle() {
        let spec = MotionSpec::from_config(&yl_core::config::Motion::default());
        let mut flyout = Flyout::state(vec![0, 1], spec);
        assert!(flyout.is_animating(), "刚弹出时进场动画还没跑完");
        assert_eq!(flyout.alpha(), 0.0, "首帧完全透明");
        assert_eq!(flyout.scale(), 0.8, "首帧只有 0.8 倍大");

        let start = Instant::now();
        assert!(flyout.sync(start), "首帧只记时间，仍需继续请求帧");
        assert_eq!(flyout.alpha(), 0.0);

        let mut now = start;
        for _ in 0..40 {
            now += std::time::Duration::from_millis(16);
            flyout.sync(now);
        }
        assert_eq!(flyout.alpha(), 1.0, "640ms 后应完全实心");
        assert_eq!(flyout.scale(), 1.0, "640ms 后应长到原尺寸");
        assert!(!flyout.is_animating(), "收敛后必须回到阻塞，不再抢帧");
    }

    #[test]
    fn closing_keeps_the_surface_until_the_menu_is_gone() {
        let spec = MotionSpec::from_config(&yl_core::config::Motion::default());
        let mut flyout = Flyout::state(vec![0], spec);
        let mut now = Instant::now();
        for _ in 0..60 {
            now += std::time::Duration::from_millis(16);
            if !flyout.sync(now) {
                break;
            }
        }
        assert!(!flyout.is_animating(), "先停稳在展开态");

        flyout.close();
        assert!(flyout.is_closing());
        assert!(!flyout.is_gone(), "刚开始退场时表面不能拆");
        flyout.sync(now + std::time::Duration::from_millis(16));

        for _ in 0..60 {
            now += std::time::Duration::from_millis(16);
            if !flyout.sync(now) {
                break;
            }
        }
        assert!(flyout.is_gone(), "弹层缩回去之后表面才能销毁");
        assert_eq!(flyout.scale(), 0.8, "收起态必须回到 0.8 倍");
        assert_eq!(flyout.alpha(), 0.0, "收起态必须完全透明");
    }

    #[test]
    fn hit_testing_survives_the_growth() {
        // 展开到一半时内容整体缩小，指针坐标按同一原点逆变换，命中仍落在
        // 同一格上——格子矩形本身一个像素都没动。
        let spec = MotionSpec::from_config(&yl_core::config::Motion::default());
        let mut flyout = Flyout::state(vec![0, 1], spec);
        let start = Instant::now();
        flyout.sync(start);
        let mut now = start;
        for _ in 0..4 {
            now += std::time::Duration::from_millis(16);
            flyout.sync(now);
        }
        let scale = flyout.scale();
        assert!(scale > 0.8 && scale < 1.0, "半路上应该比终态小：{scale}");

        let (ox, oy) = flyout.origin();
        let cell = flyout.cells[1];
        // 屏幕坐标 = 原点 + (逻辑坐标 − 原点) × 缩放。
        let screen_x = ox + (cell.center_x() - ox) * scale;
        let screen_y = oy + (cell.center_y() - oy) * scale;
        let (lx, ly) = flyout.local_point(screen_x, screen_y);
        assert_eq!(hit(&flyout.cells, lx, ly), Some(1), "动画期间不能点错格子");
    }
}
