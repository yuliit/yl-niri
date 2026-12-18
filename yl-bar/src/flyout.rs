//! 应用托盘浮层：Win11 那种点一下折叠箭头才弹出来的「隐藏图标」面板。
//!
//! 浮层是状态栏进程自己的第二个 layer 表面，而不是复用 `yl-panel` 的浮层：
//! 托盘图标本来就在本进程的 `tray` 模块里，交给面板就得再开一条数据通道、
//! 把像素图跨进程传一遍，换来的只有延迟和「面板里的图标过期」这类问题。
//!
//! 尺寸与格子位置都是纯计算，可以脱离 Wayland 单测：一格放一个图标，
//! 一行最多 [`COLS`] 个，超出的往下换行，最后一行不满时居中。
//!
//! 收起有三条路，合起来才是完整的「点到别处就收起」：点状态栏上的箭头切回、
//! 点浮层以外的窗口（`FocusLost`）、指针离开浮层超过 [`LEAVE_GRACE_MS`]。
//! 最后一条是兜底——浮层用 `OnDemand` 键盘，还没被点过时根本不会有焦点变化。

use std::time::Instant;

use yl_ui::geom::Rect;
use yl_ui::{FeedbackSet, Frame, MotionSpec};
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
/// 折叠箭头是常驻的（Win11 的「隐藏图标」按钮也一直在），所以总会有
/// 「点开了但还没有应用注册」的时候；这时给一句话，而不是一个空玻璃框。
pub const EMPTY_SIZE: (u32, u32) = (PAD as u32 * 2 + 116, PAD as u32 * 2 + 24);

/// 指针离开浮层后等这么久再收起。
///
/// 不能一离开就收：从浮层往上够状态栏上的箭头，途中必然先离开浮层，
/// 立刻收起的话，那一下点击会把刚关掉的浮层又打开，看起来像点不动。
const LEAVE_GRACE_MS: u64 = 400;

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
    /// 指针离开的时刻；`None` 表示指针还在浮层上或从没进来过。
    pub left_at: Option<Instant>,
    feedback: FeedbackSet,
}

impl Flyout {
    /// 悬停的格子变了才返回 `true`，避免每次移动都重画。
    pub fn set_hover(&mut self, hover: Option<usize>) -> bool {
        if self.hover == hover {
            return false;
        }
        self.hover = hover;
        // 指针回到浮层上就撤销收起倒计时；离开时由 `on_leave` 自己计时，
        // 这里不能顺手清掉，否则「离开」这一步会把自己刚记下的时刻抹掉。
        if hover.is_some() {
            self.left_at = None;
        }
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

    /// 指针在浮层里移动：撤销收起倒计时，再更新悬停的格子。
    ///
    /// 必须和 [`set_hover`](Self::set_hover) 分开：指针停在格子之间的缝隙或
    /// 内边距上时命中不到任何格子，只看「悬停变了没有」会把倒计时留着，
    /// 结果指针明明在浮层上，浮层却按点收起来。
    pub fn on_motion(&mut self, cell: Option<usize>) -> bool {
        self.left_at = None;
        self.set_hover(cell)
    }

    /// 指针离开浮层，开始算收起倒计时。
    pub fn on_leave(&mut self) -> bool {
        self.left_at = Some(Instant::now());
        let hover = self.set_hover(None);
        let press = self.set_press(None);
        hover | press
    }

    /// 浮层自己是否还有动画要推进：主循环据此决定要不要按帧醒着。
    pub fn is_animating(&self) -> bool {
        self.feedback.is_animating()
    }

    /// 推进一帧反馈动画，返回是否还有动画在跑。
    pub fn sync(&mut self, now: Instant) -> bool {
        self.feedback
            .sync(self.cells.len(), self.hover, self.press, now)
    }

    /// 第 `index` 格的反馈进度。
    pub fn feedback(&self, index: usize) -> yl_ui::Feedback {
        self.feedback.get(index)
    }

    /// 指针离开多久了；没离开过就是 `None`。
    pub fn leave_elapsed(&self) -> Option<u64> {
        self.left_at.map(|at| at.elapsed().as_millis() as u64)
    }

    /// 离开是否已经超过宽限期。
    pub fn leave_expired(&self) -> bool {
        self.leave_elapsed().is_some_and(|ms| ms >= LEAVE_GRACE_MS)
    }

    /// 离宽限期结束还有多久，用来把主循环的等待掐短。
    pub fn leave_remaining(&self) -> Option<u64> {
        self.leave_elapsed()
            .map(|ms| LEAVE_GRACE_MS.saturating_sub(ms))
    }
}

impl Flyout {
    /// 只算几何与状态，不建表面：几何可以脱离 Wayland 单测，
    /// 建表面这一步留给 [`open`]。
    fn state(visible: Vec<usize>, spec: MotionSpec) -> Self {
        Flyout {
            surface: 0,
            size: size(visible.len()),
            cells: cells(visible.len()),
            visible,
            frame: None,
            hover: None,
            press: None,
            left_at: None,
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
    fn leaving_starts_the_grace_timer() {
        let mut flyout = Flyout::state(vec![0, 1], MotionSpec::still());
        assert!(flyout.leave_remaining().is_none());
        flyout.set_hover(Some(1));
        assert!(flyout.on_leave());
        assert_eq!(flyout.hover, None);
        assert!(flyout.leave_remaining().is_some());
        // 指针回来就撤销收起。
        flyout.set_hover(Some(1));
        assert!(flyout.leave_remaining().is_none());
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
        let tokens = Tokens::from_bar(&bar.colors, 1.0, 1.0);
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
    fn moving_inside_the_padding_cancels_the_countdown() {
        let mut flyout = Flyout::state(vec![0, 1], MotionSpec::still());
        flyout.on_motion(Some(0));
        assert!(flyout.on_leave());
        // 回到内边距上：命中不到格子，但仍然在浮层表面里。
        assert!(!flyout.on_motion(None));
        assert!(flyout.leave_remaining().is_none());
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
}
