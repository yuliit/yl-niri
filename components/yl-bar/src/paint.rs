//! 状态栏绘制：先算三段几何，再把背景与内容画到画布上。
//!
//! 左岛是「应用标题 + 窗口胶囊」，中岛是「工作区胶囊 + 时钟」，右岛是
//! 「状态图标 + 电量」。胶囊与图标都先画反馈层再画内容，顺序与命中测试一致，
//! 指针悬停时看到的高亮就是会响应的那块。

use std::borrow::Cow;

use yl_core::generated::BarFile;
use yl_ui::geom::Rect;
use yl_ui::icon;
use yl_ui::widget;
use yl_ui::Spacing;
use yl_ui::TypeScale;
use yl_ui::{
    radius_all, Canvas, Color, Elevation, Feedback, Frame, Shape, TextEngine,
    Tokens,
};
use yl_wayland::WorkspaceInfo;

use crate::flyout::{self, Flyout};
use crate::layout::{
    island_rect, BarLayout, Content, Region, CLOSE_GAP, CLOSE_SIZE, ISLAND_PAD,
    PILL_PAD,
};
use crate::power::Battery;
use crate::state::BarState;
use crate::status::TrayKind;
use crate::tray;

/// 电池与状态图标的边长。
const ICON_SIZE: f32 = 16.0;
/// 窗口胶囊里应用图标的边长；胶囊高度不够时再等比收一点。
pub const WINDOW_ICON: f32 = 18.0;
/// 电池图标与百分比之间的间距。
const ICON_GAP: f32 = Spacing::standard().xxs;
/// 左岛标题最多占表面宽度的比例。
const TITLE_SHARE: f32 = 0.34;
/// 单个胶囊文字的最大宽度，超长名字截断成省略号。
const MAX_PILL_TEXT: f32 = 72.0;
/// 电量低于这个百分比时改用错误色。
const LOW_PERCENT: u8 = 15;
/// 标题为空时显示的占位品牌名。
const WORDMARK: &str = "yl-niri";
/// 胶囊悬停时主色淡染的透明度；按下再叠 0.6 倍。
const PILL_TINT: f64 = 0.16;
/// 岛屿悬停时的主色淡染：面积大，透明度比胶囊更低才不会糊成一片。
const ISLAND_TINT: f64 = 0.10;
/// 窗口关闭按钮悬停时的错误色淡染；按下再叠 0.6 倍。
const CLOSE_TINT: f64 = 0.20;

/// 画一帧状态栏，并把本帧使用的布局交还给调用方。
///
/// 命中测试直接用这份布局，指针事件与画面因此永远对齐。
pub fn draw(frame: &mut Frame, bar: &BarFile, state: &BarState) -> BarLayout {
    let Frame {
        canvas,
        text,
        tokens,
        ..
    } = frame;
    let tokens: &Tokens = tokens;
    canvas.clear(Color::TRANSPARENT);

    let scale = TypeScale::from_base(bar.font_size);
    let shape = Shape::from_bar(bar.island_radius, bar.chip_radius);
    let surface = canvas.bounds();

    // 标题与时钟只读，直接借用状态里的字符串，避免每帧克隆两份堆内存。
    let title = match state.title.is_empty() {
        true => WORDMARK,
        false => state.title.as_str(),
    };
    let title_w = text
        .measure(title, scale.label)
        .min(surface.w * TITLE_SHARE);
    let clock = state.clock.as_str();
    // 时钟宽度按「最宽的数字」算死，不按当前时刻实测：比例字体里 `1` 比
    // `8` 窄不少，按当前字符串算的话每跳一分钟中岛就要重新居中一次，
    // 左边的工作区胶囊会跟着左右抖。
    let clock_w = clock_width(text, bar.clock_seconds, scale.label);

    let labels = workspace_labels(&state.workspaces);
    let pill_widths: Vec<f32> = labels
        .iter()
        .map(|label| {
            text.measure(label, scale.label).min(MAX_PILL_TEXT) + PILL_PAD * 2.0
        })
        .collect();
    // 放不下时以激活工作区为中心截取，当前所在的工作区必须看得见。
    let focus = state
        .workspaces
        .iter()
        .position(|workspace| workspace.active)
        .unwrap_or(0);
    // 窗口胶囊按 Win11 的做法只画应用图标，宽度固定。找不到图标时
    // 退回与启动器一致的首字母头像，形状统一，不会一半文字一半图标。
    // 右侧再留一格关闭按钮：没有标题栏的应用（客户端不画 CSD 的那些）
    // 靠它关窗，不必记快捷键。
    let window_widths: Vec<f32> =
        vec![
            PILL_PAD * 2.0 + WINDOW_ICON + CLOSE_GAP + CLOSE_SIZE;
            state.windows.len()
        ];
    let window_focus = state
        .windows
        .iter()
        .position(|window| window.focused)
        .unwrap_or(0);
    let icon_widths: Vec<f32> = vec![ICON_SIZE; state.tray.len()];

    let battery_label = state.battery.map(|b| percent_label(b.percent));
    let battery_w = match &battery_label {
        Some(label) => {
            ICON_SIZE + ICON_GAP + text.measure(label, scale.label_small)
        }
        None => 0.0,
    };

    let layout = BarLayout::compute(
        surface,
        ISLAND_PAD,
        Content {
            title_w,
            clock_w,
            pills: &pill_widths,
            windows: &window_widths,
            icons: &icon_widths,
            battery_w,
            focus,
            window_focus,
        },
    );
    let left_bg = island_rect(layout.left, ISLAND_PAD);
    let center_bg = island_rect(layout.center, ISLAND_PAD);
    let right_bg = island_rect(layout.right, ISLAND_PAD);

    match bar.is_islands() {
        true => {
            // 岛屿是浮在壁纸上的，先铺投影再铺表面，才有「浮起」的层次。
            draw_shadow(canvas, tokens, left_bg, shape.large);
            draw_shadow(canvas, tokens, center_bg, shape.large);
            if layout.right.w > 0.0 {
                draw_shadow(canvas, tokens, right_bg, shape.large);
            }
            draw_island(canvas, tokens, left_bg, shape.large);
            draw_island(canvas, tokens, center_bg, shape.large);
            if layout.right.w > 0.0 {
                draw_island(canvas, tokens, right_bg, shape.large);
            }
        }
        false => draw_island(canvas, tokens, surface, shape.medium),
    }

    draw_feedback(canvas, tokens, &layout, shape, state, battery_w);

    text.draw_ellipsized(
        canvas,
        title,
        layout.title,
        scale.label,
        tokens.on_surface,
    );
    // 字号与标题、胶囊一致：状态栏只有一套正文层级，时钟不该单独放大。
    text.draw_centered(
        canvas,
        clock,
        layout.clock,
        scale.label,
        tokens.on_surface,
    );
    draw_windows(canvas, text, tokens, &layout, state, shape);
    draw_workspaces(
        canvas, text, tokens, &layout, &labels, state, scale, shape,
    );
    draw_tray(canvas, tokens, &layout, state);

    if let (Some(battery), Some(label)) = (state.battery, battery_label) {
        draw_battery(
            canvas,
            text,
            tokens,
            layout.battery,
            scale,
            battery,
            &label,
        );
    }

    layout
}

/// 悬停 / 按下反馈：铺在岛屿表面之上、文字之下。
fn draw_feedback(
    canvas: &mut Canvas,
    tokens: &Tokens,
    layout: &BarLayout,
    shape: Shape,
    state: &BarState,
    battery_w: f32,
) {
    widget::hover_tint(
        canvas,
        island_rect(layout.left, ISLAND_PAD),
        radius_all(shape.large),
        tokens.primary,
        state.feedback_of(Region::Title),
        ISLAND_TINT,
    );
    widget::hover_tint(
        canvas,
        island_rect(layout.center, ISLAND_PAD),
        radius_all(shape.large),
        tokens.primary,
        state.feedback_of(Region::Clock),
        ISLAND_TINT,
    );
    if battery_w > 0.0 {
        widget::hover_tint(
            canvas,
            island_rect(layout.right, ISLAND_PAD),
            radius_all(shape.large),
            tokens.primary,
            state.feedback_of(Region::Battery),
            ISLAND_TINT,
        );
    }
    for (index, pill) in layout.windows.iter().enumerate() {
        widget::hover_tint(
            canvas,
            *pill,
            radius_all(shape.pill(pill.h)),
            tokens.primary,
            state.feedback_of(Region::Window(layout.window_start + index)),
            PILL_TINT,
        );
    }
    for (index, pill) in layout.pills.iter().enumerate() {
        widget::hover_tint(
            canvas,
            *pill,
            radius_all(shape.pill(pill.h)),
            tokens.primary,
            state.feedback_of(Region::Workspace(layout.pill_start + index)),
            PILL_TINT,
        );
    }
    for (index, cell) in layout.icons.iter().enumerate() {
        draw_tray_feedback(
            canvas,
            tokens,
            *cell,
            state.feedback_of(Region::Tray(index)),
            shape.small,
        );
    }
}

/// 托盘图标的悬停反馈：以图标为中心、随悬停进度长出来的圆角方块。
///
/// 图标只有 16px，整格 16×30 铺 8% 白色几乎看不出来；这里换成主色淡染的
/// 方块加一圈主色描边：面积刚好包住图标，指针一放上去就有一块明确的
/// 「可点」高亮。方块边长取「图标 + 6」，相邻图标间距 10px，满格时仍有
/// 4px 缝隙，放大幅度不会顶到隔壁。
fn draw_tray_feedback(
    canvas: &mut Canvas,
    tokens: &Tokens,
    cell: Rect,
    feedback: Feedback,
    radius_cap: f32,
) {
    let side = ICON_SIZE + 6.0;
    let base = Rect::new(
        cell.center_x() - side * 0.5,
        cell.center_y() - side * 0.5,
        side,
        side,
    );
    widget::hover_chip(
        canvas,
        base,
        feedback,
        tokens,
        radius_cap,
        widget::CHIP_TRAY,
    );
}

/// 窗口胶囊：每个胶囊只画应用图标，聚焦与否只改图标配色，紧急窗口用错误色。
///
/// 焦点不铺底色：合成器已经给聚焦窗口画了边框，状态栏里再垫一层容器色会把
/// 表面盖成一块实心灰，反而比边框更抢眼。
///
/// 胶囊内容画应用图标（Win11 任务栏的辨认方式），图标由主循环预解码，绘制
/// 阶段只做一次贴图。套件自己的组件优先用内置图标（与启动器结果行同源），
/// 其余应用查图标主题，查不到才退回首字母头像。
fn draw_windows(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    layout: &BarLayout,
    state: &BarState,
    shape: Shape,
) {
    for (index, rect) in layout.windows.iter().enumerate() {
        let window_index = layout.window_start + index;
        let Some(window) = state.windows.get(window_index) else {
            continue;
        };
        // 聚焦状态交给合成器的窗口边框：这里再铺一层容器色，会把状态栏的
        // 表面盖成一块实心灰，比边框本身还显眼。
        // 图标按短边取方，胶囊太矮时收一点，保证四周留出内边距。
        // 横向贴左：右边那一格留给关闭按钮。
        let side = WINDOW_ICON.min(rect.h - 4.0).max(1.0);
        let icon_rect = Rect::new(
            rect.x + PILL_PAD + (WINDOW_ICON - side) * 0.5,
            rect.center_y() - side * 0.5,
            side,
            side,
        );
        // 聚焦只体现在配色上：图标染主色，不再铺底色。
        let color = match window.focused {
            true => tokens.primary,
            false => tokens.on_surface_variant,
        };
        // 套件组件先用内置图标，和启动器结果行共用同一套符号：图标主题里
        // 常常没有 `audio-player` 这类名字，查不到就只剩一个「Y」字。
        let drawn = yl_core::icons::builtin(&window.app_id)
            .is_some_and(|name| icon::builtin(canvas, icon_rect, name, color));
        if !drawn {
            match window_icon(state, window_index) {
                Some(icon) => canvas.draw_rgba(
                    icon_rect,
                    icon.width,
                    icon.height,
                    &icon.pixels,
                ),
                None if yl_core::icons::is_terminal(&window.app_id) => {
                    // 终端类应用没有图标主题条目，退回首字母只会是一个看不出
                    // 用途的字；统一画 `>_` 提示符，和 Win11 的终端一致。
                    icon::terminal(canvas, icon_rect, color);
                }
                None => {
                    let name = window.short_name();
                    let seed = name.chars().count();
                    let foreground = widget::avatar(
                        canvas,
                        icon_rect,
                        tokens,
                        &shape,
                        seed,
                        window.focused,
                    );
                    let initial: String = name
                        .chars()
                        .next()
                        .map(|ch| ch.to_uppercase().to_string())
                        .unwrap_or_default();
                    text.draw_centered(
                        canvas,
                        &initial,
                        icon_rect,
                        side * 0.62,
                        foreground,
                    );
                }
            }
        }
        // 紧急窗口在图标右上角点一颗错误色圆点，图标不跟着改色。
        if window.urgent {
            let dot = (side * 0.30).max(2.0);
            canvas.fill_circle(
                icon_rect.right() - dot * 0.5,
                icon_rect.y + dot * 0.5,
                dot * 0.5,
                tokens.error,
            );
        }
        // 关闭按钮：常驻不隐藏，悬停时换成错误色并铺一层浅底，鼠标一停
        // 就知道这块是「关掉这个窗口」。按下态复用胶囊自己的反馈进度。
        let Some(close) = layout.window_close.get(index) else {
            continue;
        };
        let hovered = state.hover == Some(Region::WindowClose(window_index));
        let feedback = state.feedback_of(Region::WindowClose(window_index));
        widget::hover_tint(
            canvas,
            Rect::new(
                close.x - CLOSE_GAP * 0.5,
                rect.y + 3.0,
                close.w + CLOSE_GAP,
                rect.h - 6.0,
            ),
            radius_all(shape.pill(close.h)),
            tokens.error,
            feedback,
            CLOSE_TINT,
        );
        let close_color = match hovered {
            true => tokens.error,
            false => tokens.on_surface_variant,
        };
        icon::close(canvas, *close, close_color);
    }
}

/// 取第 `index` 个窗口的应用图标。
fn window_icon(state: &BarState, index: usize) -> Option<&yl_core::png::Image> {
    state.window_icons.get(index).and_then(Option::as_ref)
}

/// 工作区胶囊：激活项填主色，紧急项用错误色，其余用次级文字色。
#[allow(clippy::too_many_arguments)]
fn draw_workspaces(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    layout: &BarLayout,
    labels: &[Cow<'_, str>],
    state: &BarState,
    scale: TypeScale,
    shape: Shape,
) {
    for (index, rect) in layout.pills.iter().enumerate() {
        let workspace_index = layout.pill_start + index;
        let (Some(workspace), Some(label)) = (
            state.workspaces.get(workspace_index),
            labels.get(workspace_index),
        ) else {
            continue;
        };
        let color = match (workspace.active, workspace.urgent) {
            (true, _) => {
                canvas.fill_rounded_rect(
                    *rect,
                    radius_all(shape.pill(rect.h)),
                    tokens.primary,
                );
                tokens.on_primary
            }
            (false, true) => tokens.error,
            (false, false) => tokens.on_surface_variant,
        };
        let inner = Rect::new(
            rect.x + PILL_PAD,
            rect.y,
            (rect.w - PILL_PAD * 2.0).max(0.0),
            rect.h,
        );
        text.draw_ellipsized(canvas, label, inner, scale.label, color);
    }
}

/// 右岛状态图标：网络、蓝牙、音量、输入法、快捷设置入口、应用托盘入口，
/// 不可用时用描边色画但仍然可点。第三方应用的图标不在这里，它们在浮层里。
fn draw_tray(
    canvas: &mut Canvas,
    tokens: &Tokens,
    layout: &BarLayout,
    state: &BarState,
) {
    for (index, rect) in layout.icons.iter().enumerate() {
        let Some(item) = state.tray.get(index) else {
            continue;
        };
        let feedback = state.feedback_of(Region::Tray(index));
        let color = match item.active {
            true => tokens.on_surface,
            false => tokens.outline,
        };
        // 悬停时图标本身也向主色靠一点：底色方块是「可点」的信号，图标
        // 变色是「正在指它」的信号，两者叠起来反馈才够明确。
        let color = color.lerp(tokens.primary, 0.55 * feedback.hover);
        let icon_rect = Rect::new(
            rect.x,
            rect.center_y() - ICON_SIZE * 0.5,
            ICON_SIZE,
            ICON_SIZE,
        );
        match item.kind {
            TrayKind::Network => {
                icon::wifi(canvas, icon_rect, item.level, color)
            }
            TrayKind::NetworkWired => icon::network(canvas, icon_rect, color),
            TrayKind::Bluetooth => icon::bluetooth(canvas, icon_rect, color),
            TrayKind::Audio => icon::volume(
                canvas,
                icon_rect,
                f32::from(item.level) / 100.0,
                item.muted,
                color,
            ),
            TrayKind::Ime => {
                // 输入法图标不跟着中英文切换变灰：灰掉看着像「坏了」。
                // 状态改用右上角一个小圆点表示——亮起是中文输入，熄灭是英文。
                icon::keyboard(
                    canvas,
                    icon_rect,
                    tokens
                        .on_surface
                        .lerp(tokens.primary, 0.55 * feedback.hover),
                );
                let dot = ICON_SIZE * 0.16;
                canvas.fill_circle(
                    icon_rect.right() - dot,
                    icon_rect.y + dot,
                    dot * 0.5,
                    match item.active {
                        true => tokens.primary,
                        false => tokens.outline.with_alpha(0.55),
                    },
                );
            }
            // 面板入口画成磁贴：与设置图标的滑杆区分开，一眼能看出是「面板」。
            TrayKind::Tray => icon::panel_tiles(canvas, icon_rect, color),
            // 应用托盘入口：Win11 的折叠箭头，浮层展开时翻向下，表示点一下收起。
            TrayKind::TrayMore => icon::chevron_dir(
                canvas,
                icon_rect,
                match state.tray_open {
                    true => (0.0, 1.0),
                    false => (0.0, -1.0),
                },
                color,
            ),
        }
    }
}

/// 一块表面岛屿：M3 的实心圆角底板。
fn draw_island(canvas: &mut Canvas, tokens: &Tokens, rect: Rect, radius: f32) {
    widget::glass(canvas, rect, radius, tokens.surface);
}

/// 岛屿投影：只画在轮廓之外，不会盖住表面本体。
fn draw_shadow(canvas: &mut Canvas, tokens: &Tokens, rect: Rect, radius: f32) {
    let shadow = Elevation::standard().level(2);
    canvas.soft_shadow(
        rect,
        radius_all(radius),
        shadow.blur,
        shadow.offset_y,
        tokens.shadow_color(shadow),
    );
}

/// 右岛：电池图标 + 百分比。
fn draw_battery(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    area: Rect,
    scale: TypeScale,
    battery: Battery,
    label: &str,
) {
    let color = battery_color(tokens, battery);
    let icon_rect = Rect::new(
        area.x,
        area.center_y() - ICON_SIZE * 0.5,
        ICON_SIZE,
        ICON_SIZE,
    );
    icon::battery(
        canvas,
        icon_rect,
        f32::from(battery.percent) / 100.0,
        battery.charging,
        color,
    );
    let label_w = text.measure(label, scale.label_small);
    let label_rect =
        Rect::new(icon_rect.right() + ICON_GAP, area.y, label_w, area.h);
    text.draw_centered(canvas, label, label_rect, scale.label_small, color);
}

/// 胶囊文字：名字为空时退回序号，保证每个工作区都有可见标识。
///
/// 有名字的工作区直接借用状态里的字符串，只有需要序号时才分配，
/// 这样每帧最多只多出几条短 `String`，不会把所有名字都克隆一遍。
fn workspace_labels(workspaces: &[WorkspaceInfo]) -> Vec<Cow<'_, str>> {
    workspaces
        .iter()
        .enumerate()
        .map(|(index, workspace)| match workspace.name.is_empty() {
            true => Cow::Owned((index + 1).to_string()),
            false => Cow::Borrowed(workspace.name.as_str()),
        })
        .collect()
}

/// 充电用主色，低电量用错误色，其余用次级文字色。
fn battery_color(tokens: &Tokens, battery: Battery) -> Color {
    if battery.charging {
        return tokens.primary;
    }
    if battery.percent <= LOW_PERCENT {
        tokens.error
    } else {
        tokens.on_surface_variant
    }
}

/// 百分比文本。
/// 时钟区域的固定宽度。
///
/// 时钟是定长字符串（`HH:MM` 或 `HH:MM:SS`），但比例字体里每个数字的宽度
/// 并不相同。这里把 `0..=9` 逐个量一遍取最宽值，按固定的字位宽度算总宽：
/// 数字怎么跳，中岛宽度都不变，左侧的工作区胶囊因此不会左右移动。
fn clock_width(text: &mut TextEngine, with_seconds: bool, size: f32) -> f32 {
    let mut digit = 0.0_f32;
    for value in 0..=9u8 {
        digit = digit.max(text.measure(&value.to_string(), size));
    }
    let colon = text.measure(":", size);
    let (digits, colons) = match with_seconds {
        true => (6.0, 2.0),
        false => (4.0, 1.0),
    };
    digit * digits + colon * colons
}

fn percent_label(percent: u8) -> String {
    format!("{percent}%")
}

/// 画一帧应用托盘浮层：一块表面岛屿，里面按格子摆第三方图标。
///
/// 浮层表面就是岛屿本身，不画投影——投影得画在表面之外，而表面之外
/// 会被合成器裁掉，硬画只会得到一圈脏边。
///
/// 进出场走 M3 菜单弹层：内容画在离屏层上，再绕贴靠角按 `0.8 → 1` 缩放、
/// 按不透明度淡入，合成回表面。表面尺寸与格子矩形都不动，屏幕上看到的却是
/// 整块从箭头底下长出来（或缩回去），命中测试只需按同一个原点做逆变换。
pub fn draw_flyout(
    frame: &mut Frame,
    bar: &BarFile,
    flyout: &Flyout,
    icons: &[tray::Icon],
) {
    frame.menu(
        flyout.scale(),
        flyout.origin(),
        flyout.alpha(),
        |canvas, text, tokens| {
            draw_flyout_content(canvas, text, tokens, bar, flyout, icons)
        },
    );
}

fn draw_flyout_content(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    bar: &BarFile,
    flyout: &Flyout,
    icons: &[tray::Icon],
) {
    canvas.clear(Color::TRANSPARENT);

    let shape = Shape::from_bar(bar.island_radius, bar.chip_radius);
    let surface = canvas.bounds();
    draw_island(canvas, tokens, surface, shape.large);

    // 还没有应用注册时画一句话：空表面框看起来像画错了。
    if flyout.visible.is_empty() {
        let scale = TypeScale::from_base(bar.font_size);
        text.draw_centered(
            canvas,
            flyout::EMPTY_TEXT,
            surface,
            scale.label,
            tokens.on_surface_variant,
        );
        return;
    }

    for (index, cell) in flyout.cells.iter().enumerate() {
        widget::feedback_overlay(
            canvas,
            *cell,
            radius_all(shape.small),
            tokens,
            flyout.feedback(index),
        );
        let Some(icon_index) = flyout.visible.get(index) else {
            continue;
        };
        let icon_rect = Rect::new(
            cell.center_x() - flyout::ICON * 0.5,
            cell.center_y() - flyout::ICON * 0.5,
            flyout::ICON,
            flyout::ICON,
        );
        match icons.get(*icon_index).and_then(|icon| icon.pixmap.as_ref()) {
            Some(pixmap) => canvas.draw_rgba(
                icon_rect,
                pixmap.width,
                pixmap.height,
                &pixmap.rgba,
            ),
            None => icon::tray_chip(canvas, icon_rect, tokens.on_surface),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::TITLE_GAP;
    use crate::status::{TrayItem, TrayKind};
    use yl_core::niri::Window;
    use yl_ui::config::load_bar;
    use yl_ui::MotionSpec;

    fn workspace(name: &str, active: bool) -> WorkspaceInfo {
        WorkspaceInfo {
            id: name.to_string(),
            name: name.to_string(),
            active,
            ..WorkspaceInfo::default()
        }
    }

    fn window(id: u64, app_id: &str, focused: bool) -> Window {
        Window {
            id,
            app_id: app_id.to_string(),
            title: app_id.to_string(),
            focused,
            ..Window::default()
        }
    }

    fn frame() -> Frame {
        let bar = load_bar();
        let tokens = Tokens::from_bar(&bar.colors);
        Frame::new(400, 32, tokens, TextEngine::new("mono", "mono"))
    }

    #[test]
    fn islands_paint_with_rounded_corners() {
        let bar = load_bar();
        let mut frame = frame();
        let mut state = BarState::new(MotionSpec::still());
        state.clock = String::from("12:00");
        let layout = draw(&mut frame, &bar, &state);
        assert!(frame.canvas.pixel(2, 16)[3] > 0);
        assert!(frame.canvas.pixel(200, 16)[3] > 0);
        assert_eq!(frame.canvas.pixel(0, 0)[3], 0);
        // 交给调用方的布局必须落在表面内，命中测试才能用。
        assert!(layout.center.center_x() > 0.0);
        assert!(layout.center.center_x() < 400.0);
    }

    #[test]
    fn workspaces_and_tray_share_one_layout() {
        let bar = load_bar();
        let mut frame = frame();
        let mut state = BarState::new(MotionSpec::still());
        state.clock = String::from("12:00");
        state.set_workspaces(vec![workspace("1", true), workspace("2", false)]);
        state.set_tray(vec![
            TrayItem {
                kind: TrayKind::Network,
                active: true,
                level: 4,
                muted: false,
            },
            TrayItem {
                kind: TrayKind::Tray,
                active: true,
                level: 0,
                muted: false,
            },
        ]);
        let layout = draw(&mut frame, &bar, &state);
        assert_eq!(layout.pills.len(), 2);
        assert_eq!(layout.icons.len(), 2);
        // 胶囊、图标、时钟都必须在同一份布局里互相让位。
        assert!(layout.pills.last().unwrap().right() <= layout.clock.x);
        assert!(layout.icons.last().unwrap().right() <= layout.battery.x);
        assert!(layout.center.right() <= layout.right.x);
    }

    #[test]
    fn active_pill_is_filled_with_primary() {
        let bar = load_bar();
        let mut frame = frame();
        let mut state = BarState::new(MotionSpec::still());
        state.set_workspaces(vec![workspace("1", true)]);
        let layout = draw(&mut frame, &bar, &state);
        let pill = layout.pills[0];
        let center = frame
            .canvas
            .pixel(pill.center_x() as u32, pill.center_y() as u32);
        assert!(center[3] > 0, "激活胶囊必须有不透明底色");
    }

    #[test]
    fn windows_paint_chips_beside_the_title() {
        let bar = load_bar();
        let mut frame = frame();
        let mut state = BarState::new(MotionSpec::still());
        state.set_windows(vec![
            window(1, "code", true),
            window(2, "yl-term", false),
        ]);
        let layout = draw(&mut frame, &bar, &state);
        // 400 宽的测试表面放不下两个胶囊时按聚焦项截取，至少得留下一个。
        assert!(!layout.windows.is_empty());
        assert_eq!(layout.window_start, 0);
        assert_eq!(layout.windows[0].x, layout.title.right() + TITLE_GAP);
        // 聚焦不再铺底色（那会把状态栏的表面盖成一块实心灰），改由
        // 图标配色表达；胶囊中心一定落在图标笔画或首字母上，像素非透明即可。
        let focused = layout.windows[0];
        let pixel = frame
            .canvas
            .pixel(focused.center_x() as u32, focused.center_y() as u32);
        assert!(pixel[3] > 0, "聚焦窗口胶囊必须有不透明底色");
        assert!(layout.left.right() <= layout.center.x);
    }

    #[test]
    fn hovering_the_close_button_tints_that_corner() {
        let bar = load_bar();
        let mut state = BarState::new(MotionSpec::still());
        state.set_windows(vec![window(1, "code", true)]);

        let mut plain = frame();
        let layout = draw(&mut plain, &bar, &state);
        let close = layout.window_close[0];
        // 取关闭按钮底板上、图标笔画之外的一点：只有悬停底色会改变它。
        let probe = (close.x + 1.5, close.center_y());
        let before = plain.canvas.pixel(probe.0 as u32, probe.1 as u32);

        state.set_hover(Some(Region::WindowClose(0)));
        state.sync(std::time::Instant::now());
        let mut hovered = frame();
        let layout = draw(&mut hovered, &bar, &state);
        let after = hovered.canvas.pixel(probe.0 as u32, probe.1 as u32);
        assert_eq!(layout.windows.len(), 1);
        assert_ne!(before, after, "悬停关闭按钮必须画出错误色底板");
    }

    #[test]
    fn hovering_a_tray_icon_paints_a_chip() {
        let bar = load_bar();
        let mut state = BarState::new(MotionSpec::still());
        state.set_tray(vec![TrayItem {
            kind: TrayKind::Tray,
            active: true,
            level: 0,
            muted: false,
        }]);

        let mut plain = frame();
        let layout = draw(&mut plain, &bar, &state);
        let cell = layout.icons[0];
        // 取图标下沿外、悬停方块之内的点：图标本身画不到这里，只有悬停底色
        // 会改变它，正好能区分「方块跟着悬停长出来」和「图标自己的笔画」。
        let probe = (cell.center_x(), cell.center_y() + 9.5);
        let before = plain.canvas.pixel(probe.0 as u32, probe.1 as u32);

        state.set_hover(Some(Region::Tray(0)));
        state.sync(std::time::Instant::now());
        let mut hovered = frame();
        draw(&mut hovered, &bar, &state);
        let after = hovered.canvas.pixel(probe.0 as u32, probe.1 as u32);
        assert_ne!(before, after, "悬停托盘图标必须画出高亮方块");
    }

    #[test]
    fn percent_label_has_no_padding() {
        assert_eq!(percent_label(7), "7%");
    }

    #[test]
    fn clock_width_does_not_depend_on_the_digits() {
        // 时钟宽度必须是常量：不同数字组成的同一长度时刻宽度要一致，
        // 否则每跳一分钟中岛重新居中，左边的工作区胶囊就会左右抖。
        // 用真实字体量，占位字体每个字宽都一样，测不出这个问题。
        let bar = load_bar();
        let mut text = yl_ui::text_engine_for(&bar.font);
        let scale = TypeScale::from_base(bar.font_size);
        let sample = clock_width(&mut text, true, scale.label);
        for clock in ["01:02:03", "11:11:11", "19:48:59", "00:00:00"] {
            assert!(
                text.measure(clock, scale.label) <= sample + 0.01,
                "{clock} 比预留宽度还宽"
            );
        }
        // 秒开与秒关两种格式各有一套宽度，后者明显更窄。
        let short = clock_width(&mut text, false, scale.label);
        assert!(short < sample);
    }
}
