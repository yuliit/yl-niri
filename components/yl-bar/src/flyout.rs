//! 应用托盘浮层：点一下状态栏上的折叠箭头才弹出来的「隐藏图标」面板。
//!
//! 浮层是状态栏进程自己的第二个 layer 表面，而不是复用 `yl-panel` 的浮层：
//! 托盘图标本来就在本进程的 `tray` 模块里，交给面板就得再开一条数据通道、
//! 把像素图跨进程传一遍，换来的只有延迟和「面板里的图标过期」这类问题。
//!
//! 尺寸与格子位置都是纯计算，可以脱离 Wayland 单测：一格放一个图标，
//! 一行最多 [`COLS`] 个，超出的往下换行，最后一行不满时居中。
//!
//! 收起按浮层语义来：浮层一出现就独占键盘，于是收起只有三条确定的
//! 路径——点状态栏上的箭头切回、点浮层以外的窗口（`FocusLost`）、按 Esc。
//! 指针挪开不收起，也没有任何倒计时：浮层只在「点别处」或 Esc 时关闭，
//! 鼠标飘走照旧留着，否则「想去点浮层里另一个图标」的人会被误伤。

use std::time::Instant;

use yl_core::generated::BarFile;
use yl_ui::geom::Rect;
use yl_ui::paint::FrameUpload;
use yl_ui::{
    change, DrawerTransition, FeedbackSet, Frame, MotionSpec, TextEngine,
    TypeRole, TypeScale,
};
use yl_wayland::{
    Anchors, App, Keyboard, Layer, LayerOptions, Margin, SurfaceId,
};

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

/// 抽屉的滑入方向：浮层从表面的哪条边滑进来。
///
/// 方向跟着状态栏贴的那条边走：顶栏从上面掉下来、底栏从下面升上来、左栏
/// 从左边推出来、右栏从右边推出来。折叠箭头也用同一份方向，于是「箭头指
/// 哪、抽屉就从哪来」始终对得上。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slide {
    /// 从上往下滑入：浮层挂在顶栏下面。
    Down,
    /// 从下往上滑入：浮层挂在底栏上面。
    Up,
    /// 从左往右滑入：浮层挂在左栏右边。
    Right,
    /// 从右往左滑入：浮层挂在右栏左边。
    Left,
}

impl Slide {
    /// 状态栏位置对应的滑入方向；认不出的位置按顶栏处理。
    pub fn from_position(position: &str) -> Self {
        match position {
            "bottom" => Self::Up,
            "left" => Self::Right,
            "right" => Self::Left,
            _ => Self::Down,
        }
    }

    /// 内容移动的单位方向：抽屉收起时整块朝反方向退出去。
    pub fn motion(self) -> (f32, f32) {
        match self {
            Self::Down => (0.0, 1.0),
            Self::Up => (0.0, -1.0),
            Self::Right => (1.0, 0.0),
            Self::Left => (-1.0, 0.0),
        }
    }

    /// 行程取滑动轴上的边长：竖着滑用高度，横着滑用宽度。
    fn travel(self, size: (u32, u32)) -> f32 {
        match self {
            Self::Down | Self::Up => size.1 as f32,
            Self::Right | Self::Left => size.0 as f32,
        }
    }

    /// 折叠箭头的朝向：收起时指向抽屉要出来的方向，展开时指回去。
    pub fn arrow(self, open: bool) -> (f32, f32) {
        let (x, y) = self.motion();
        match open {
            true => (-x, -y),
            false => (x, y),
        }
    }
}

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

/// 窗口右键菜单四周的内边距。
pub const MENU_PAD: f32 = 8.0;
/// 菜单里标题那一行的高度。
pub const MENU_HEADER: f32 = 20.0;
/// 标题与选项行之间的间隙。
pub const MENU_HEADER_GAP: f32 = 2.0;
/// 菜单选项行的高度，与 M3 菜单项同档，点起来不局促。
pub const MENU_ROW: f32 = 32.0;
/// 选项行里图标的边长。
pub const MENU_ICON: f32 = 16.0;
/// 图标与选项文字之间的间隙。
pub const MENU_GAP: f32 = 8.0;
/// 菜单的最小宽度：只有两个字时也不至于挤成一条。
pub const MENU_MIN_W: f32 = 132.0;
/// 标题的最大宽度，超出的截断补省略号。
pub const MENU_TITLE_MAX: f32 = 200.0;

/// 「关闭窗口」这一行的文字。
pub const CLOSE_LABEL: &str = "关闭窗口";

/// 窗口右键菜单的尺寸（像素）。
///
/// 宽度按标题与选项行实测取宽者，标题过长就截断：菜单宽度必须在这里定死，
/// 表面建好之后不能再变。
pub fn menu_size(
    text: &mut TextEngine,
    font_size: u32,
    title: &str,
) -> (u32, u32) {
    let scale = TypeScale::from_base(font_size);
    let title_w = text
        .measure(title, scale.role(TypeRole::BodySmall))
        .min(MENU_TITLE_MAX);
    let row_w = MENU_ICON
        + MENU_GAP
        + text.measure(CLOSE_LABEL, scale.role(TypeRole::Body));
    let width = (title_w.max(row_w) + MENU_PAD * 2.0).max(MENU_MIN_W);
    let height = MENU_PAD * 2.0 + MENU_HEADER + MENU_HEADER_GAP + MENU_ROW;
    (width.round() as u32, height.round() as u32)
}

/// 菜单里标题与选项行的矩形（相对浮层左上角）。
///
/// 返回 `(标题, 选项行)`；选项行就是菜单唯一的可点格子，命中测试按它走。
pub fn menu_cells(size: (u32, u32)) -> (Rect, Rect) {
    let width = size.0 as f32 - MENU_PAD * 2.0;
    let header = Rect::new(MENU_PAD, MENU_PAD, width, MENU_HEADER);
    let row = Rect::new(
        MENU_PAD,
        MENU_PAD + MENU_HEADER + MENU_HEADER_GAP,
        width,
        MENU_ROW,
    );
    (header, row)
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

/// 横向条上浮层与目标的对齐方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    /// 浮层左缘对齐目标左缘：窗口胶囊的菜单挂在胶囊下面，往右展开。
    Left,
    /// 浮层右缘对齐目标右缘：托盘入口在最右端，菜单只能往左展开。
    Right,
}

/// 浮层贴靠被点目标：贴哪条边跟着状态栏走。
///
/// 顶栏从目标下面掉出来、底栏从上面升上来、竖条从侧面推出来。横向条上
/// 浮层按 `align` 对齐目标的左缘或右缘，竖向条上浮层顶缘对齐目标顶缘——
/// 看上去就是挂在那个目标上，而不是屏幕某个角落。
pub fn options(
    bar: &BarFile,
    target: Rect,
    size: (u32, u32),
    align: Align,
) -> LayerOptions {
    let side = bar.margin_side as i32;
    // layer 边距不是从屏幕边缘量起：状态栏的 exclusive zone 连同它自己的
    // 边距先把可用区切走一圈（见 [`BarFile::usable_inset`]），浮层再按边距
    // 从切口往里摆。减掉这一圈，浮层本体才真的贴着栏、只隔一档窗口间距。
    let inset = bar.usable_inset();
    // 顶 / 底栏：浮层上缘距屏幕边缘 = 边距 + 厚度 + 边距，与窗口顶缘同一条线。
    let gap = (bar.panel_top() - inset).max(0);
    // 左 / 右栏：浮层挂在栏的侧面，横向让出「贴边边距 + 厚度 + 窗口间距」。
    let cross = (side + bar.height as i32 + bar.window_gap.round() as i32
        - inset)
        .max(0);
    // 贴靠目标在屏幕上的纵向位置。竖向条上下也留着 `margin_side`，所以
    // 表面内的坐标加上它才是屏幕坐标。
    let top = side + target.y.round() as i32;
    // 竖向条上目标底缘的屏幕位置：托盘入口贴在栏的末端，浮层得挂上去。
    let bottom = side + target.bottom().round() as i32;
    // 对齐目标的一条边。两种写法都不依赖屏幕宽度，横竖排布都能直接算。
    let left = match align {
        Align::Left => side + target.x.round() as i32,
        Align::Right => side + target.right().round() as i32 - size.0 as i32,
    };
    // 竖向条上没有「屏幕高度」可算，但目标底缘一定在屏幕里：让浮层底缘
    // 与它齐平，整块就自动收在屏幕内，不用去猜屏幕有多长。
    let vertical_top = match align {
        Align::Left => top,
        Align::Right => (bottom - size.1 as i32).max(0),
    };
    let mut options = LayerOptions {
        layer: Layer::Overlay,
        width: size.0,
        height: size.1,
        exclusive: false,
        keyboard: Keyboard::Exclusive,
        namespace: String::from("yl-bar-flyout"),
        ..LayerOptions::default()
    };
    match Slide::from_position(&bar.position) {
        Slide::Down => {
            options.anchors = Anchors::TOP.with(Anchors::LEFT);
            options.margin = Margin::new(gap, 0, 0, left);
        }
        Slide::Up => {
            options.anchors = Anchors::BOTTOM.with(Anchors::LEFT);
            options.margin = Margin::new(0, 0, gap, left);
        }
        Slide::Right => {
            options.anchors = Anchors::TOP.with(Anchors::LEFT);
            options.margin = Margin::new(vertical_top, 0, 0, cross);
        }
        Slide::Left => {
            options.anchors = Anchors::TOP.with(Anchors::RIGHT);
            options.margin = Margin::new(vertical_top, cross, 0, 0);
        }
    }
    options
}

/// 浮层里装的内容：决定画什么、点下去做什么。
pub enum Kind {
    /// 应用托盘：一格一个第三方图标。
    Tray,
    /// 窗口胶囊的右键菜单：标题加一行「关闭窗口」。
    Window { id: u64, title: String },
}

/// 一个已经建好表面的浮层。
pub struct Flyout {
    /// 浮层自己的 layer 表面；`0` 只出现在建表面之前。
    pub surface: SurfaceId,
    pub size: (u32, u32),
    /// 菜单的标题矩形；托盘浮层里为空。
    pub header: Option<Rect>,
    pub cells: Vec<Rect>,
    pub kind: Kind,
    /// 抽屉滑入方向：跟着状态栏贴的那条边走。
    pub slide: Slide,
    /// 浮层上要显示的图标在托盘快照里的下标。
    ///
    /// 存的是原始下标而不是格子序号：点击时要拿它去 `tray.activate`，
    /// 少一层换算就少一次「点第 2 个却激活了第 3 个」的机会。
    pub visible: Vec<usize>,
    pub frame: Option<Frame>,
    /// 逐行增量上传：浮层每帧都会整块重画，真正变的往往只有一格悬停高亮。
    ///
    /// 长期持有的只有每行一个指纹，像素直接写进共享内存那一格的映射里，
    /// 不再需要一份整帧镜像。
    pub upload: FrameUpload,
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
    /// 出现 / 收起动画：抽屉式，整块内容沿状态栏那条边的方向滑进滑出。
    ///
    /// 位移只发生在合成这一层：格子矩形一个像素都不动，于是动画期间指针
    /// 仍落在看到的那一格上——只要命中测试按同样的位移修正坐标即可。
    drawer: DrawerTransition,
    feedback: FeedbackSet,
}

impl Flyout {
    /// 菜单对应的窗口 id；托盘浮层返回 `None`。
    ///
    /// 输入处理只关心「这块浮层是菜单还是托盘」，给它一个 id 比让调用方
    /// 自己去 match [`Kind`] 更省事，也不会漏掉新加的种类。
    pub fn window_id(&self) -> Option<u64> {
        match self.kind {
            Kind::Window { id, .. } => Some(id),
            Kind::Tray => None,
        }
    }

    /// 悬停的格子变了才返回 `true`，避免每次移动都重画。
    pub fn set_hover(&mut self, hover: Option<usize>) -> bool {
        change::set_if_changed(&mut self.hover, hover)
    }

    /// 记录按下的格子。
    pub fn set_press(&mut self, press: Option<usize>) -> bool {
        change::set_if_changed(&mut self.press, press)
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
        self.drawer.is_animating() || self.feedback.is_animating()
    }

    /// 抽屉的行程：滑动轴上的整条边长。
    ///
    /// 竖着滑取高度、横着滑取宽度：收起时内容刚好整体退到表面之外，被表面
    /// 自然裁掉，一个像素都不剩。
    pub fn travel(&self) -> f32 {
        self.slide.travel(self.size)
    }

    /// 这一帧整块内容要平移多少像素。
    ///
    /// 位移沿 [`Slide::motion`] 的方向：收起时朝反方向退出表面，展开时归零。
    pub fn offset(&self) -> (f32, f32) {
        let (mx, my) = self.slide.motion();
        let shift = self.drawer.offset(self.travel());
        (mx * shift, my * shift)
    }

    /// 抽屉的展开进度：`0` 收起、`1` 展开。
    ///
    /// 状态栏据此把被挂载的那块岛屿收成实心，让抽屉看起来是从栏里长出来的；
    /// 退场途中会沿同一段进度放回玻璃，与抽屉的折返同步。
    pub fn progress(&self) -> f32 {
        self.drawer.progress()
    }

    /// 屏幕上的指针坐标换回浮层的逻辑坐标。
    ///
    /// 展开期间整块内容在平移，指针坐标按同一段位移做逆变换，逻辑坐标就与
    /// 静止时一致；格子位置因此完全不用跟着动画改，也不会点错格子。
    pub fn local_point(&self, x: f32, y: f32) -> (f32, f32) {
        let (ox, oy) = self.offset();
        (x - ox, y - oy)
    }

    /// 开始收起；表面要留到 [`Flyout::is_gone`] 为真才销毁。
    pub fn close(&mut self) {
        self.drawer.close();
    }

    /// 退场中途又被点了回来：把抽屉重新拉开。
    pub fn reopen(&mut self) {
        self.drawer.open();
    }

    /// 正在退场。
    pub fn is_closing(&self) -> bool {
        self.drawer.is_closing()
    }

    /// 退场跑完了，表面可以销毁。
    pub fn is_gone(&self) -> bool {
        self.drawer.is_gone()
    }

    /// 推进一帧反馈动画，返回是否还有动画在跑。
    pub fn sync(&mut self, now: Instant) -> bool {
        let drawer = self.drawer.sync(now);
        let feedback =
            self.feedback
                .sync(self.cells.len(), self.hover, self.press, now);
        feedback || drawer
    }

    /// 第 `index` 格的反馈进度。
    pub fn feedback(&self, index: usize) -> yl_ui::Feedback {
        self.feedback.get(index)
    }
}

impl Flyout {
    /// 只算几何与状态，不建表面：几何可以脱离 Wayland 单测，
    /// 建表面这一步留给 [`open`]。
    fn state(visible: Vec<usize>, slide: Slide, spec: MotionSpec) -> Self {
        let size = size(visible.len());
        // 抽屉一条弹簧就够：浮层从状态栏那条边滑出来，收回去就原路推回去。
        let mut drawer = DrawerTransition::new(spec);
        // 浮层一建出来就是要展开的，抽屉从收起态开始滑。
        drawer.open();
        Flyout {
            surface: 0,
            size,
            header: None,
            cells: cells(visible.len()),
            kind: Kind::Tray,
            slide,
            visible,
            frame: None,
            upload: FrameUpload::new(),
            hover: None,
            press: None,
            focused: false,
            drawer,
            feedback: FeedbackSet::new(spec),
        }
    }

    /// 窗口右键菜单：标题行不可点，下面一行才是选项。
    fn menu_state(
        id: u64,
        title: String,
        size: (u32, u32),
        slide: Slide,
        spec: MotionSpec,
    ) -> Self {
        let mut drawer = DrawerTransition::new(spec);
        drawer.open();
        let (header, row) = menu_cells(size);
        Flyout {
            surface: 0,
            size,
            header: Some(header),
            cells: vec![row],
            kind: Kind::Window { id, title },
            slide,
            visible: Vec::new(),
            frame: None,
            upload: FrameUpload::new(),
            hover: None,
            press: None,
            focused: false,
            drawer,
            feedback: FeedbackSet::new(spec),
        }
    }
}

/// 建好浮层表面并挂到被点的图标上；`visible` 是这一帧要显示的图标下标。
///
/// 建表面失败不该影响状态栏：调用方照常画状态栏，只是没有浮层可展开。
pub fn open(
    app: &mut App,
    options: LayerOptions,
    slide: Slide,
    visible: Vec<usize>,
    spec: MotionSpec,
) -> Result<Flyout, String> {
    let mut flyout = Flyout::state(visible, slide, spec);
    flyout.surface = app
        .create_layer(&options)
        .map_err(|error| error.to_string())?;
    Ok(flyout)
}

/// 建好窗口右键菜单的表面并挂到胶囊旁边。
///
/// 贴靠方向由调用方按状态栏位置算好（顶栏挂下方、底栏挂上方、竖条挂侧边），
/// 这里只管几何与抽屉状态。
pub fn open_menu(
    app: &mut App,
    options: LayerOptions,
    slide: Slide,
    id: u64,
    title: String,
    size: (u32, u32),
    spec: MotionSpec,
) -> Result<Flyout, String> {
    let mut flyout = Flyout::menu_state(id, title, size, slide, spec);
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
        let mut flyout =
            Flyout::state(vec![0, 1], Slide::Down, MotionSpec::still());
        flyout.set_hover(Some(1));
        assert!(flyout.on_leave());
        assert_eq!(flyout.hover, None);
        // 指针回来照常高亮，浮层本身一直留着。
        assert!(flyout.set_hover(Some(1)));
        assert_eq!(flyout.hover, Some(1));
    }

    #[test]
    fn focus_arrives_only_after_the_surface_is_mapped() {
        let mut flyout =
            Flyout::state(vec![0, 1], Slide::Down, MotionSpec::still());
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
        let state = Flyout::state(vec![0, 1], Slide::Down, MotionSpec::still());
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
        let mut flyout =
            Flyout::state(vec![0, 1], Slide::Down, MotionSpec::still());
        flyout.on_motion(Some(0));
        assert!(flyout.on_leave());
        // 回到内边距上：命中不到格子，但仍然在浮层表面里。
        assert!(!flyout.on_motion(None));
        assert_eq!(flyout.hover, None);
    }

    #[test]
    fn hover_and_press_share_the_cell_grid() {
        let mut flyout =
            Flyout::state(vec![0, 1, 2], Slide::Down, MotionSpec::still());
        assert!(flyout.set_hover(Some(1)));
        assert!(!flyout.set_hover(Some(1)));
        assert!(flyout.set_press(Some(1)));
        assert!(!flyout.sync(Instant::now()));
        assert_eq!(flyout.feedback(1).hover, 1.0);
        assert_eq!(flyout.feedback(1).press, 1.0);
        assert_eq!(flyout.feedback(0).hover, 0.0);
    }

    #[test]
    fn entrance_slides_in_then_goes_back_to_idle() {
        let spec = MotionSpec::from_config(&yl_core::config::Motion::default());
        let mut flyout = Flyout::state(vec![0, 1], Slide::Down, spec);
        assert!(flyout.is_animating(), "刚弹出时进场动画还没跑完");
        let travel = flyout.travel();
        assert_eq!(flyout.offset(), (0.0, -travel), "首帧整块在表面之外");

        let start = Instant::now();
        assert!(flyout.sync(start), "首帧只记时间，仍需继续请求帧");
        assert_eq!(flyout.offset(), (0.0, -travel));

        let mut now = start;
        for _ in 0..60 {
            now += std::time::Duration::from_millis(16);
            flyout.sync(now);
        }
        assert_eq!(flyout.offset(), (0.0, 0.0), "1s 后应滑到位");
        assert!(!flyout.is_animating(), "收敛后必须回到阻塞，不再抢帧");
    }

    #[test]
    fn drawer_direction_follows_the_bar_side() {
        // 抽屉从状态栏那条边滑进来：顶栏往下、底栏往上、竖条朝侧边。
        let spec = MotionSpec::from_config(&yl_core::config::Motion::default());
        for (position, slide, motion) in [
            ("top", Slide::Down, (0.0, 1.0)),
            ("bottom", Slide::Up, (0.0, -1.0)),
            ("left", Slide::Right, (1.0, 0.0)),
            ("right", Slide::Left, (-1.0, 0.0)),
        ] {
            // 刚建出来还没推进过一帧：位移就是整条行程，方向一看便知。
            let flyout = Flyout::state(vec![0, 1], slide, spec);
            let travel = flyout.travel();
            let (mx, my) = slide.motion();
            assert_eq!((mx, my), motion, "{position} 栏的滑入方向不对");
            // 收起态整块朝滑入方向的反方向退出去。
            assert_eq!(
                flyout.offset(),
                (-mx * travel, -my * travel),
                "{position} 栏的抽屉方向不对"
            );
            // 箭头指向抽屉要出来的方向，展开后翻回去。
            assert_eq!(slide.arrow(false), motion);
            assert_eq!(slide.arrow(true), (-motion.0, -motion.1));
        }
        assert_eq!(Slide::from_position("top"), Slide::Down);
        assert_eq!(Slide::from_position("bottom"), Slide::Up);
        assert_eq!(Slide::from_position("left"), Slide::Right);
        assert_eq!(Slide::from_position("right"), Slide::Left);
    }

    #[test]
    fn travel_follows_the_slide_axis() {
        let size = (120, 48);
        assert_eq!(Slide::Down.travel(size), 48.0);
        assert_eq!(Slide::Up.travel(size), 48.0);
        assert_eq!(Slide::Right.travel(size), 120.0);
        assert_eq!(Slide::Left.travel(size), 120.0);
    }

    #[test]
    fn closing_keeps_the_surface_until_the_drawer_is_gone() {
        let spec = MotionSpec::from_config(&yl_core::config::Motion::default());
        let mut flyout = Flyout::state(vec![0], Slide::Down, spec);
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
        assert!(flyout.is_gone(), "抽屉推回去之后表面才能销毁");
        assert_eq!(
            flyout.offset(),
            (0.0, -flyout.travel()),
            "收起态必须整块退出去"
        );
    }

    #[test]
    fn menu_knows_which_window_it_belongs_to() {
        let spec = MotionSpec::from_config(&yl_core::config::Motion::default());
        let menu = Flyout::menu_state(
            42,
            String::from("终端"),
            (120, 72),
            Slide::Down,
            spec,
        );
        assert_eq!(menu.window_id(), Some(42), "菜单要认得自己的窗口");
        let tray = Flyout::state(vec![0], Slide::Down, spec);
        assert_eq!(tray.window_id(), None, "托盘浮层不是菜单");
    }

    #[test]
    fn right_clicking_the_same_chip_closes_then_reopens_the_menu() {
        // 开关的两个分支：收起后马上再右键，抽屉要能从当前位置折返，
        // 否则菜单会停在退场态里，看起来像「点了没反应」。
        let spec = MotionSpec::from_config(&yl_core::config::Motion::default());
        let mut menu = Flyout::menu_state(
            7,
            String::from("窗口"),
            (120, 72),
            Slide::Down,
            spec,
        );
        menu.close();
        assert!(menu.is_closing(), "第二次右键应该开始收起");
        menu.reopen();
        assert!(!menu.is_closing(), "退场途中再右键要把抽屉推回来");
        assert!(menu.is_animating(), "折返要演完，主循环得按帧醒着");
    }

    #[test]
    fn hit_testing_survives_the_slide() {
        // 展开到一半时内容整体还在表面之外，指针坐标按同一段位移逆变换，
        // 命中仍落在同一格上——格子矩形本身一个像素都没动。
        let spec = MotionSpec::from_config(&yl_core::config::Motion::default());
        let mut flyout = Flyout::state(vec![0, 1], Slide::Down, spec);
        let start = Instant::now();
        flyout.sync(start);
        let mut now = start;
        for _ in 0..4 {
            now += std::time::Duration::from_millis(16);
            flyout.sync(now);
        }
        let (ox, oy) = flyout.offset();
        assert!(
            oy < 0.0 && oy > -flyout.travel(),
            "半路上应该还在表面之外：{oy}"
        );
        assert_eq!(ox, 0.0, "竖着滑不该有横向位移");

        let cell = flyout.cells[1];
        // 屏幕坐标 = 逻辑坐标 + 位移。
        let screen_x = cell.center_x() + ox;
        let screen_y = cell.center_y() + oy;
        let (lx, ly) = flyout.local_point(screen_x, screen_y);
        assert_eq!(hit(&flyout.cells, lx, ly), Some(1), "动画期间不能点错格子");
    }

    #[test]
    fn hit_testing_survives_a_sideways_slide() {
        // 横着滑的浮层同样不能点错格子：位移换到 x 轴上，逆变换照样对得上。
        let spec = MotionSpec::from_config(&yl_core::config::Motion::default());
        let mut flyout = Flyout::state(vec![0, 1], Slide::Right, spec);
        let start = Instant::now();
        flyout.sync(start);
        let mut now = start;
        for _ in 0..4 {
            now += std::time::Duration::from_millis(16);
            flyout.sync(now);
        }
        let (ox, oy) = flyout.offset();
        assert!(ox < 0.0 && ox > -flyout.travel(), "半路上应该还在表面之外");
        assert_eq!(oy, 0.0, "横着滑不该有纵向位移");

        let cell = flyout.cells[1];
        let (lx, ly) =
            flyout.local_point(cell.center_x() + ox, cell.center_y() + oy);
        assert_eq!(hit(&flyout.cells, lx, ly), Some(1), "动画期间不能点错格子");
    }
}
