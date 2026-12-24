//! 状态栏绘制：先算两组几何，再把背景与内容画到画布上。
//!
//! 起始组是「开始按钮 + 工作区胶囊 + 窗口胶囊」，末端组是「状态图标 +
//! 电量」，时钟单独居中。胶囊与图标都先画反馈层再画内容，顺序与命中测试
//! 一致，指针悬停时看到的高亮就是会响应的那块。
//!
//! 顶 / 底栏横向排布，左 / 右栏竖向排布：同一份几何在两种主轴下各画一遍，
//! 竖条里没有关闭按钮（胶囊只有一格宽），右键关窗照样可用。

use yl_core::generated::BarFile;
use yl_ui::geom::Rect;
use yl_ui::icon;
use yl_ui::widget;
use yl_ui::Spacing;
use yl_ui::TypeScale;
use yl_ui::{
    radius_all, Canvas, Color, Feedback, Frame, Material, Shape, TextEngine,
    Tokens, TypeRole,
};

use crate::flyout::{self, Flyout, Kind};
use crate::layout::{
    island_rect, Axis, BarLayout, Content, Region, ISLAND_PAD, PILL_CROSS,
    PILL_PAD,
};
use crate::power::Battery;
use crate::state::BarState;
use crate::status::TrayKind;
use crate::tray;
use crate::weather::{Condition, Report};

/// 状态图标的墨迹高度：一排图标都按这个值统一。
///
/// 图标按 24 网格画，四周留 2 单位安全边距，所以 16px 外框里墨迹只有 13px。
/// 这里统一按「墨迹高 13px」换算画布：正方形图标的外框正好 16×16，长方形
/// 图标的外框按自己的比例变宽。高度一致、宽窄有别，整体仍然是 16px 的尺寸，
/// 不会像按墨迹撑满 16px 那样整排发胖。
const GLYPH_HEIGHT: f32 = 13.0;
/// 窗口胶囊里应用图标的边长；胶囊横截尺寸不够时再等比收一点。
pub const WINDOW_ICON: f32 = 18.0;
/// 电池图标与百分比之间的间距。
const ICON_GAP: f32 = Spacing::standard().xxs;
/// 选中工作区胶囊的长度，按胶囊高度（与状态图标同高）换算：约 2.2 倍。
///
/// 未选中胶囊取它的 2/3，于是选中项 29px、未选中项 19px（横截 13px）。如果
/// 选中项只有 1.8 倍，未选中项就只剩 15.6px，圆角一收（半径是高度的一半）
/// 看着几乎是个圆；把选中项拉长一档，两个胶囊才都读得出是横的。
const ACTIVE_PILL_SHARE: f32 = 2.2;
/// 未选中胶囊相对选中胶囊的长度比例：短三分之一左右，横向形态不变。
const IDLE_SHARE: f32 = 2.0 / 3.0;
/// 电量低于这个百分比时改用错误色。
const LOW_PERCENT: u8 = 15;
/// 胶囊悬停时主色淡染的透明度；按下再叠 0.6 倍。
const PILL_TINT: f64 = 0.16;
/// 岛屿悬停时的主色淡染：面积大，透明度比胶囊更低才不会糊成一片。
const ISLAND_TINT: f64 = 0.10;
/// 窗口右键菜单里「关闭窗口」这一行悬停时的错误色淡染。
const CLOSE_TINT: f64 = 0.20;
/// 日期与时间之间的间距。
const DATE_GAP: f32 = Spacing::standard().xs;
/// 气温文本预留的最坏情况：两位负数再带度数，够宽又不会被常规气温撑破。
const WX_TEMP_WORST: i16 = -99;
/// 夜里用月牙替代太阳的起始 / 结束小时：白天 `6..19`。
const NIGHT_START: u8 = 6;
const NIGHT_END: u8 = 19;

/// 各类状态图标在 24 网格里的墨迹外框，与 `yl_ui::icon` 的构图一一对应。
fn ink_of(kind: TrayKind) -> icon::Ink {
    match kind {
        TrayKind::Network => icon::WIFI_INK,
        TrayKind::NetworkWired => icon::NETWORK_INK,
        TrayKind::Bluetooth => icon::BLUETOOTH_INK,
        TrayKind::Audio => icon::VOLUME_INK,
        TrayKind::Ime => icon::KEYBOARD_INK,
        TrayKind::Tray => icon::QUICK_INK,
        TrayKind::TrayMore => icon::CHEVRON_INK,
    }
}

/// 图标的画布：边长按墨迹高度反算，宽窄交给构图自己的比例。
fn ink_box(ink: icon::Ink, cx: f32, cy: f32) -> Rect {
    let side = ink.frame(GLYPH_HEIGHT);
    Rect::new(cx - side * 0.5, cy - side * 0.5, side, side)
}

/// 图标在排布里占的宽度：至少一格方形，长方形按比例加一点。
fn ink_slot(ink: icon::Ink) -> f32 {
    ink.width(GLYPH_HEIGHT).max(GLYPH_HEIGHT)
}

/// 合成粗体：同一段字往右挪一像素再描一遍。
///
/// 文本引擎只加载家族的 Regular 字重，没有单独的 Bold 面；这里的「粗」靠
/// 重叠描两遍做出来——两遍字形并在一起，笔画变宽、字距不变。中文字体往往
/// 只带一个 Regular，这也是唯一可行的加粗方式。第二遍的位移按设备缩放取
/// 整像素，否则两遍会落在同一格栅格上，只剩颜色变深、笔画一点没变宽。
fn draw_bold_centered(
    text: &mut TextEngine,
    canvas: &mut Canvas,
    label: &str,
    rect: Rect,
    size: f32,
    color: Color,
) {
    let embolden = text.scale().round().max(1.0);
    let width = text.measure(label, size);
    // 居中按「加粗后」的总宽算：多出来的那一像素也让出，字才真正落在正中。
    let x = rect.x + (rect.w - width - embolden) * 0.5;
    let baseline =
        rect.y + (rect.h + text.ascent(size) - text.descent(size)) * 0.5;
    text.draw(canvas, label, x, baseline, size, color);
    text.draw(canvas, label, x + embolden, baseline, size, color);
}

/// 可见内容的矩形：从表面里让出 `margin_top` 的小数部分。
///
/// layer-shell 的边距只收整数，1.5px 拆成「1px 边距 + 表面内 0.5px 留白」。
/// 表面因此比可见内容厚 1px（见 [`BarFile::surface_thickness`]），绘制时按
/// 小数部分从贴屏幕的那条边内缩，多出来的透明部分落在另一端。
fn content_rect(bar: &BarFile, bounds: Rect) -> Rect {
    let frac = bar.margin_top.fract() as f32;
    let extra = match frac > 0.0 {
        true => 1.0,
        false => 0.0,
    };
    // 贴屏幕边缘的那条边先让出 frac，剩下的透明留给另一端。
    let inset = match bar.is_bottom() || bar.is_right() {
        true => extra - frac,
        false => frac,
    };
    let thickness = bar.height as f32;
    match bar.is_vertical() {
        true => Rect::new(bounds.x + inset, bounds.y, thickness, bounds.h),
        false => Rect::new(bounds.x, bounds.y + inset, bounds.w, thickness),
    }
}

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
    let surface = content_rect(bar, canvas.bounds());
    let axis = match bar.is_vertical() {
        true => Axis::Vertical,
        false => Axis::Horizontal,
    };

    // 开始按钮是固定大小的四宫格，不再按标题文字量宽。
    let start_w = ink_slot(icon::TILES_INK);
    let clock = state.clock.as_str();
    let date = state.date.as_str();
    // 时钟长度按「最宽的数字」算死，不按当前时刻实测：比例字体里 `1` 比
    // `8` 窄不少，按当前字符串算的话每跳一分钟末端组就要重新排一次，
    // 左边的工作区胶囊会跟着左右抖。
    let time_w =
        clock_width(text, bar.clock_seconds, scale.role(TypeRole::Body));
    // 竖条只有一格宽，放不下「日期 + 时间」并排，只显示时间。
    let date_w = match date.is_empty() || axis.is_vertical() {
        true => 0.0,
        false => date_width(text, scale.role(TypeRole::Body)),
    };
    // 天气同样只横排显示：图标加气温在竖条里挤不下。宽度按最坏情况预留，
    // 有数据与否都不改变中岛尺寸，第一次拉到天气时也不会突然变宽。
    let weather_on = bar.weather && matches!(axis, Axis::Horizontal);
    let weather_icon_w = ink_slot(icon::WEATHER_INK);
    let temp_w = temp_width(text, scale.role(TypeRole::Body));
    let weather_w = match weather_on {
        true => DATE_GAP + weather_icon_w + ICON_GAP + temp_w,
        false => 0.0,
    };
    let clock_w = match date_w {
        0.0 => time_w + weather_w,
        _ => date_w + DATE_GAP + time_w + weather_w,
    };

    // 工作区胶囊不写序号：选中项一段长胶囊、未选中项一段短胶囊，长短
    // 一眼就能分辨当前在哪。高度与状态图标同高，横竖条都按这个横截换算。
    let pill_cross = PILL_CROSS;
    let pill_active_w = pill_cross * ACTIVE_PILL_SHARE;
    let pill_idle_w = pill_active_w * IDLE_SHARE;
    let pill_widths: Vec<f32> = state
        .workspaces
        .iter()
        .map(|workspace| match workspace.active {
            true => pill_active_w,
            false => pill_idle_w,
        })
        .collect();
    // 放不下时以激活工作区为中心截取，当前所在的工作区必须看得见。
    let focus = state
        .workspaces
        .iter()
        .position(|workspace| workspace.active)
        .unwrap_or(0);
    // 窗口胶囊按 Win11 的做法只画应用图标，长度固定。找不到图标时
    // 退回与启动器一致的首字母头像，形状统一，不会一半文字一半图标。
    // 胶囊里不再有关闭按钮：左键整块都是「切换到这个窗口」，关窗走右键菜单。
    let window_widths = vec![PILL_PAD * 2.0 + WINDOW_ICON; state.windows.len()];
    let window_focus = state
        .windows
        .iter()
        .position(|window| window.focused)
        .unwrap_or(0);
    // 每个状态图标按自己的墨迹宽度占位：正方形占一格，长条形再宽一点，
    // 一排下来高度一致、宽窄有别，不会有的挤有的空。
    let icon_widths: Vec<f32> = state
        .tray
        .iter()
        .map(|item| ink_slot(ink_of(item.kind)))
        .collect();

    let battery_label = state.battery.map(|b| percent_label(b.percent));
    let battery_ink = ink_slot(icon::BATTERY_INK);
    let battery_w = match &battery_label {
        // 横排时图标与百分比并排；竖排时上下叠放，长度按两行的行高算。
        Some(label) => match axis {
            Axis::Horizontal => {
                battery_ink
                    + ICON_GAP
                    + text.measure(label, scale.role(TypeRole::BodySmall))
            }
            Axis::Vertical => {
                battery_ink
                    + ICON_GAP
                    + text.line_height(scale.role(TypeRole::BodySmall))
            }
        },
        None => 0.0,
    };

    let layout = BarLayout::compute(
        surface,
        ISLAND_PAD,
        axis,
        Content {
            start_w,
            clock_w,
            pills: &pill_widths,
            windows: &window_widths,
            icons: &icon_widths,
            battery_w,
            focus,
            window_focus,
        },
    );
    let start_bg = island_rect(layout.start, ISLAND_PAD, axis);
    let end_bg = island_rect(layout.end, ISLAND_PAD, axis);
    let clock_bg = island_rect(layout.clock, ISLAND_PAD, axis);

    let material = Material::from_bar(bar);
    let shadow = material.island_shadow();
    // 只有被抽屉挂住的那块岛屿收光：抽屉挂在哪儿，就由哪块岛屿与它合成
    // 一整块，其余岛屿保持原来的材质——整条栏一起变实，会像换了套配色。
    let fill_of = |rect: Rect| {
        let attached = match state.attach_at {
            Some(at) if spans(rect, axis, at) => state.attached,
            _ => 0.0,
        };
        material.island(tokens, attached)
    };
    match bar.is_islands() {
        true => {
            // 岛屿是浮在壁纸上的，先铺投影再铺表面，才有「浮起」的层次。
            // 时钟单独占中岛：读数在屏幕正中，两端各一组内容。
            draw_shadow(canvas, tokens, start_bg, shape.large, shadow);
            draw_shadow(canvas, tokens, clock_bg, shape.large, shadow);
            draw_shadow(canvas, tokens, end_bg, shape.large, shadow);
            draw_island(canvas, start_bg, shape.large, fill_of(start_bg));
            draw_island(canvas, clock_bg, shape.large, fill_of(clock_bg));
            draw_island(canvas, end_bg, shape.large, fill_of(end_bg));
        }
        false => draw_island(
            canvas,
            surface,
            widget::radius(surface.w, surface.h),
            fill_of(surface),
        ),
    }

    draw_feedback(canvas, tokens, &layout, shape, state);

    // 开始按钮：四宫格图标，四格小方块与设置里的面板入口同源。
    let start_rect = ink_box(
        icon::TILES_INK,
        layout.start_icon.center_x(),
        layout.start_icon.center_y(),
    );
    icon::panel_tiles(canvas, start_rect, tokens.on_surface);
    // 字号与胶囊一致：状态栏只有一套正文层级，时钟不该单独放大。
    // 中岛从左到右依次是：日期、时间、天气图标、气温。各段宽度都在上面
    // 按最坏情况算死，所以内容怎么变都只在各自的矩形里换字，不会推动
    // 整块布局，左边的工作区胶囊也就不会跟着左右抖。
    let mut cursor = layout.clock.x;
    if date_w > 0.0 {
        let date_rect =
            Rect::new(cursor, layout.clock.y, date_w, layout.clock.h);
        // 日期右对齐：时间块的左边缘因此钉死，日期位数变化只往左长。
        text.draw_right(
            canvas,
            date,
            date_rect,
            scale.role(TypeRole::Body),
            tokens.on_surface_variant,
        );
        cursor += date_w + DATE_GAP;
    }
    let time_rect = Rect::new(cursor, layout.clock.y, time_w, layout.clock.h);
    text.draw_ellipsized(
        canvas,
        clock,
        time_rect,
        scale.role(TypeRole::Body),
        tokens.on_surface,
    );
    cursor += time_w;
    // 天气还没拉到时只留出预留宽度、不画内容：中岛尺寸从一开始就固定，
    // 第一次拿到数据只是把图标和气温填进已经占好的格子。
    if weather_on {
        cursor += DATE_GAP;
        if let Some(report) = state.weather {
            let icon_rect = ink_box(
                icon::WEATHER_INK,
                cursor + weather_icon_w * 0.5,
                layout.clock.center_y(),
            );
            let night = is_night(clock);
            draw_weather(
                canvas,
                icon_rect,
                report,
                night,
                tokens.on_surface_variant,
            );
            let label = format!("{}°", report.temp);
            let temp_rect = Rect::new(
                cursor + weather_icon_w + ICON_GAP,
                layout.clock.y,
                temp_w,
                layout.clock.h,
            );
            text.draw_centered(
                canvas,
                &label,
                temp_rect,
                scale.role(TypeRole::Body),
                tokens.on_surface_variant,
            );
        }
    }
    draw_windows(canvas, text, tokens, &layout, state, shape);
    draw_workspaces(canvas, tokens, &layout, state, shape);
    draw_tray(canvas, text, tokens, bar, &layout, state);

    if let (Some(battery), Some(label)) = (state.battery, battery_label) {
        draw_battery(
            canvas,
            text,
            tokens,
            layout.battery,
            axis,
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
) {
    widget::hover_tint(
        canvas,
        island_rect(layout.start, ISLAND_PAD, layout.axis),
        radius_all(shape.large),
        tokens.primary,
        state.feedback_of(Region::Start),
        ISLAND_TINT,
    );
    widget::hover_tint(
        canvas,
        island_rect(layout.clock, ISLAND_PAD, layout.axis),
        radius_all(shape.large),
        tokens.primary,
        state.feedback_of(Region::Clock),
        ISLAND_TINT,
    );
    if layout.battery.w > 0.0 && layout.battery.h > 0.0 {
        widget::hover_tint(
            canvas,
            layout.battery,
            radius_all(widget::radius(layout.battery.w, layout.battery.h)),
            tokens.primary,
            state.feedback_of(Region::Battery),
            ISLAND_TINT,
        );
    }
    for (index, pill) in layout.windows.iter().enumerate() {
        widget::hover_tint(
            canvas,
            *pill,
            radius_all(shape.pill(pill.h.min(pill.w))),
            tokens.primary,
            state.feedback_of(Region::Window(layout.window_start + index)),
            PILL_TINT,
        );
    }
    for (index, pill) in layout.workspaces.iter().enumerate() {
        widget::hover_tint(
            canvas,
            *pill,
            radius_all(shape.pill(pill.h.min(pill.w))),
            tokens.primary,
            state
                .feedback_of(Region::Workspace(layout.workspace_start + index)),
            PILL_TINT,
        );
    }
    for (index, cell) in layout.icons.iter().enumerate() {
        draw_tray_feedback(
            canvas,
            tokens,
            *cell,
            state.feedback_of(Region::Tray(index)),
            widget::radius(cell.w, cell.h),
        );
    }
}

/// 托盘图标的悬停反馈：以图标为中心、随悬停进度长出来的圆角方块。
///
/// 图标只有 13px 墨迹，整格 16×30 铺 8% 白色几乎看不出来；这里换成主色淡染的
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
    let side = GLYPH_HEIGHT + 6.0;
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
        // 图标按短边取方，胶囊横截不够时收一点，保证四周留出内边距。
        // 横排时胶囊只有一格，图标水平居中；竖排时同样居中。
        let side = WINDOW_ICON.min(rect.w.min(rect.h) - 4.0).max(1.0);
        let icon_rect = Rect::new(
            rect.center_x() - side * 0.5,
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
    }
}

/// 取第 `index` 个窗口的应用图标。
fn window_icon(state: &BarState, index: usize) -> Option<&yl_core::png::Image> {
    state.window_icons.get(index).and_then(Option::as_ref)
}

/// 工作区胶囊：激活项填主色，紧急项用错误色，其余用次级文字色。
///
/// 胶囊里不写任何文字：选中项是一段长胶囊、未选中项是它 2/3 长的短胶囊，
/// 形态本身就说明了当前在哪，也省得为每个工作区量一遍字宽。
fn draw_workspaces(
    canvas: &mut Canvas,
    tokens: &Tokens,
    layout: &BarLayout,
    state: &BarState,
    shape: Shape,
) {
    for (index, rect) in layout.workspaces.iter().enumerate() {
        let workspace_index = layout.workspace_start + index;
        let Some(workspace) = state.workspaces.get(workspace_index) else {
            continue;
        };
        let radius = radius_all(shape.pill(rect.h.min(rect.w)));
        let fill = match (workspace.active, workspace.urgent) {
            (true, _) => tokens.primary_fill,
            (false, true) => tokens.error,
            (false, false) => tokens.outline_variant,
        };
        canvas.fill_rounded_rect(*rect, radius, fill);
    }
}

/// 右岛状态图标：网络、蓝牙、音量、输入法、快捷设置入口、应用托盘入口，
/// 不可用时用描边色画但仍然可点。第三方应用的图标不在这里，它们在浮层里。
fn draw_tray(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    bar: &BarFile,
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
        let ink = ink_of(item.kind);
        let slot = ink_slot(ink);
        let icon_rect = match layout.axis {
            Axis::Horizontal => {
                ink_box(ink, rect.x + slot * 0.5, rect.center_y())
            }
            Axis::Vertical => {
                ink_box(ink, rect.center_x(), rect.y + slot * 0.5)
            }
        };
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
            // 输入法指示器照 Win11 的做法：不画键盘、也不套底色块，直接把
            // 「中 / 英」当图标写出来。键盘图标只能说明「这儿有输入法」，中英
            // 状态还得靠角上那颗小圆点才分得出；写汉字，状态本身就是图标。
            // 加粗是为了和两侧的图标同重：汉字笔画密，常规字重在图标里显得虚。
            TrayKind::Ime => {
                let label = match item.active {
                    true => "中",
                    false => "英",
                };
                // 中英两态用同一个字色——状态图标该有的那份正文色。不像别的
                // 图标那样按可用性退到描边色：输入法没有「不可用」，只有中英
                // 之别，灰掉一个反而像坏了。
                let ink_color = tokens
                    .on_surface
                    .lerp(tokens.primary, 0.55 * feedback.hover);
                draw_bold_centered(
                    text,
                    canvas,
                    label,
                    *rect,
                    GLYPH_HEIGHT * 0.9,
                    ink_color,
                );
            }
            // 面板入口画成拨动开关：面板里全是一排开关磁贴，开关最直白。
            // 不能沿用开始菜单的 2×2 磁贴，否则两个入口在屏幕上会互相冒充。
            TrayKind::Tray => icon::quick_toggle(canvas, icon_rect, color),
            // 应用托盘入口：折叠箭头指向浮层要出来的方向——顶栏朝下、
            // 底栏朝上、竖条朝侧边；浮层展开后翻转 180° 指回去。翻转走
            // 旋转而不是换一张图：方向向量按进度转过去，中间能看到箭头
            // 扫过侧面，比「啪」地一下换个朝向柔和得多。
            TrayKind::TrayMore => {
                let (dx, dy) =
                    flyout::Slide::from_position(&bar.position).arrow(false);
                let angle =
                    dy.atan2(dx) + std::f32::consts::PI * state.tray_flip();
                icon::chevron_flat(
                    canvas,
                    icon_rect,
                    (angle.cos(), angle.sin()),
                    color,
                )
            }
        }
    }
}

/// 一块表面岛屿：M3 的实心圆角底板。
///
/// 底色由 [`Material::island`] 给出，这里只管把矩形填上——档位、透明度与
/// 主题染色都在材质那一层决定，绘制层不再算色。
fn draw_island(canvas: &mut Canvas, rect: Rect, radius: f32, fill: Color) {
    widget::glass(canvas, rect, radius, fill);
}

/// 主轴上的一个坐标是否落在这一段里。
///
/// 只看主轴：抽屉的挂点是从锚点换算来的，副轴那个坐标在不同停靠方向、不同
/// 外边距下都不一定可靠；主轴这一段足够判定是哪块岛屿被挂上了。
fn spans(rect: Rect, axis: Axis, at: f32) -> bool {
    match axis {
        Axis::Vertical => at >= rect.y && at < rect.bottom(),
        Axis::Horizontal => at >= rect.x && at < rect.right(),
    }
}

/// 浮层卡片：岛屿底板上再描一圈 1px 的轮廓。
///
/// 浮层落在深色窗口上时，实心底板与窗口底色只差一档，轮廓看不出来，眼睛
/// 会拿「里面第一行图标」当浮层的上缘，于是状态栏底下那 3px 的距离被看成
/// 十几像素的空档。描边把卡片上缘画实，浮层离状态栏多远就一眼能量出来。
fn draw_card(
    canvas: &mut Canvas,
    tokens: &Tokens,
    rect: Rect,
    radius: f32,
    fill: Color,
) {
    widget::outlined(canvas, rect, radius, tokens, fill);
}

/// 岛屿投影：只画在轮廓之外，不会盖住表面本体。
///
/// `level` 由材质的档位给出：半透明的玻璃底子配轻一档的投影，才不会显得脏。
fn draw_shadow(
    canvas: &mut Canvas,
    tokens: &Tokens,
    rect: Rect,
    radius: f32,
    level: u8,
) {
    widget::shadow(canvas, rect, radius, tokens, level);
}

/// 末端组的电量：电池图标 + 百分比。
///
/// 横排时两者并排，竖排时上下叠放——竖条只有一格宽，并排放不下。
#[allow(clippy::too_many_arguments)]
fn draw_battery(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    area: Rect,
    axis: Axis,
    scale: TypeScale,
    battery: Battery,
    label: &str,
) {
    let color = battery_color(tokens, battery);
    let battery_slot = ink_slot(icon::BATTERY_INK);
    // 电池是横的：画布按墨迹高度反算后居中，墨迹右边缘正好接上百分比。
    let icon_rect = match axis {
        Axis::Horizontal => ink_box(
            icon::BATTERY_INK,
            area.x + battery_slot * 0.5,
            area.center_y(),
        ),
        Axis::Vertical => ink_box(
            icon::BATTERY_INK,
            area.center_x(),
            area.y + battery_slot * 0.5,
        ),
    };
    icon::battery(
        canvas,
        icon_rect,
        f32::from(battery.percent) / 100.0,
        battery.charging,
        color,
    );
    let label_rect = match axis {
        Axis::Horizontal => Rect::new(
            area.x + battery_slot + ICON_GAP,
            area.y,
            text.measure(label, scale.role(TypeRole::BodySmall)),
            area.h,
        ),
        Axis::Vertical => Rect::new(
            area.x,
            icon_rect.bottom() + ICON_GAP,
            area.w,
            text.line_height(scale.role(TypeRole::BodySmall)),
        ),
    };
    text.draw_centered(
        canvas,
        label,
        label_rect,
        scale.role(TypeRole::BodySmall),
        color,
    );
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

/// 日期区域的固定宽度，对应 `12/22`。
///
/// 与 [`clock_width`] 同理：数字按最宽字位算，斜杠量一次，这样换一天、
/// 换一个月时中岛宽度都不会跳。
fn date_width(text: &mut TextEngine, size: f32) -> f32 {
    let mut digit = 0.0_f32;
    for value in 0..=9u8 {
        digit = digit.max(text.measure(&value.to_string(), size));
    }
    let slash = text.measure("/", size);
    digit * 4.0 + slash
}

/// 气温文本的固定宽度，按 `-99°` 这个最坏情况预留。
///
/// 气温会在零上与零下之间跳，位数也可能从两位掉到一位；按当前数字实测
/// 宽度的话，中岛会跟着一冷一热地左右抖，所以这里同样算死。
fn temp_width(text: &mut TextEngine, size: f32) -> f32 {
    text.measure(&format!("{WX_TEMP_WORST}°"), size)
}

/// 当前时刻算不算夜里：晴与多云据此在太阳和月牙之间换图标。
///
/// 直接用中岛已经显示的时钟串取小时，不再单独读一次系统时间：这样图标
/// 与时间永远对得上，也不会让绘制多一次系统调用。解析失败时按白天处理。
fn is_night(clock: &str) -> bool {
    let hour = clock
        .split_once(':')
        .and_then(|(hour, _)| hour.parse::<u8>().ok())
        .unwrap_or(12);
    !(NIGHT_START..NIGHT_END).contains(&hour)
}

/// 按天气状况挑图标；晴与多云再按昼夜换月牙。
fn draw_weather(
    canvas: &mut Canvas,
    rect: Rect,
    report: Report,
    night: bool,
    color: Color,
) {
    match report.condition {
        Condition::Clear => icon::weather_clear(canvas, rect, night, color),
        Condition::PartlyCloudy => {
            icon::weather_partly(canvas, rect, night, color)
        }
        Condition::Cloudy => icon::weather_cloudy(canvas, rect, color),
        Condition::Rain => icon::weather_rain(canvas, rect, color),
        Condition::Snow => icon::weather_snow(canvas, rect, color),
        Condition::Thunder => icon::weather_thunder(canvas, rect, color),
        Condition::Fog => icon::weather_fog(canvas, rect, color),
    }
}

/// 画一帧应用托盘浮层：一块表面岛屿，里面按格子摆第三方图标。
///
/// 浮层表面就是岛屿本身，不画投影——投影得画在表面之外，而表面之外
/// 会被合成器裁掉，硬画只会得到一圈脏边。
///
/// 进出场走抽屉：内容画在离屏层上，再整块沿状态栏那条边的方向平移，滑出
/// 表面的部分被自然裁掉。表面尺寸与格子矩形都不动，屏幕上看到的却是整块
/// 从状态栏底下拉下来（或推回去），命中测试只需把同一段位移减回去。
pub fn draw_flyout(
    frame: &mut Frame,
    bar: &BarFile,
    flyout: &Flyout,
    icons: &[tray::Icon],
) {
    frame.drawer(flyout.offset(), |canvas, text, tokens| match &flyout.kind {
        Kind::Tray => {
            draw_flyout_content(canvas, text, tokens, bar, flyout, icons)
        }
        Kind::Window { title, .. } => {
            draw_menu_content(canvas, text, tokens, bar, flyout, title)
        }
    });
}

/// 窗口胶囊的右键菜单：标题 + 「关闭窗口」一行。
///
/// 左键点胶囊只是切换窗口，关窗收进这里：平时看不到关闭按钮，也就不会
/// 「想切过去、手一抖却把它关了」。悬停到这一行时图标与文字一起转成错误色，
/// 明确告诉手指这一下会关掉窗口。
fn draw_menu_content(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    tokens: &Tokens,
    bar: &BarFile,
    flyout: &Flyout,
    title: &str,
) {
    canvas.clear(Color::TRANSPARENT);

    let scale = TypeScale::from_base(bar.font_size);
    let surface = canvas.bounds();
    draw_card(
        canvas,
        tokens,
        surface,
        widget::radius(surface.w, surface.h),
        Material::from_bar(bar).drawer(tokens),
    );

    if let Some(header) = flyout.header {
        text.draw_ellipsized(
            canvas,
            title,
            header,
            scale.role(TypeRole::BodySmall),
            tokens.on_surface_variant,
        );
    }

    let Some(row) = flyout.cells.first() else {
        return;
    };
    let hovered = flyout.hover == Some(0);
    widget::hover_tint(
        canvas,
        *row,
        radius_all(widget::radius_rect(*row)),
        tokens.error,
        flyout.feedback(0),
        CLOSE_TINT,
    );
    let color = match hovered {
        true => tokens.error,
        false => tokens.on_surface,
    };
    let icon_rect = Rect::new(
        row.x + flyout::MENU_PAD,
        row.center_y() - flyout::MENU_ICON * 0.5,
        flyout::MENU_ICON,
        flyout::MENU_ICON,
    );
    icon::close(canvas, icon_rect, color);
    let label = Rect::new(
        icon_rect.right() + flyout::MENU_GAP,
        row.y,
        (row.right() - icon_rect.right() - flyout::MENU_GAP).max(0.0),
        row.h,
    );
    text.draw_ellipsized(
        canvas,
        flyout::CLOSE_LABEL,
        label,
        scale.role(TypeRole::Body),
        color,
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

    let surface = canvas.bounds();
    draw_card(
        canvas,
        tokens,
        surface,
        widget::radius(surface.w, surface.h),
        Material::from_bar(bar).drawer(tokens),
    );

    // 还没有应用注册时画一句话：空表面框看起来像画错了。
    if flyout.visible.is_empty() {
        let scale = TypeScale::from_base(bar.font_size);
        text.draw_centered(
            canvas,
            flyout::EMPTY_TEXT,
            surface,
            scale.role(TypeRole::Body),
            tokens.on_surface_variant,
        );
        return;
    }

    for (index, cell) in flyout.cells.iter().enumerate() {
        widget::feedback_overlay(
            canvas,
            *cell,
            radius_all(widget::radius(cell.w, cell.h)),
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
    use crate::status::{TrayItem, TrayKind};
    use yl_core::niri::Window;
    use yl_ui::config::load_bar;
    use yl_ui::MotionSpec;
    use yl_wayland::WorkspaceInfo;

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
        // 两端岛屿各自铺底，中间留空——这是把工作区分页移出中岛后的样子。
        assert!(frame.canvas.pixel(2, 16)[3] > 0);
        assert!(frame.canvas.pixel(397, 16)[3] > 0);
        assert_eq!(frame.canvas.pixel(0, 0)[3], 0);
        // 交给调用方的布局必须落在表面内，命中测试才能用。
        assert!(layout.start.x >= 0.0);
        assert!(layout.end.right() <= 400.0);
        assert!(layout.start.right() <= layout.end.x);
    }

    #[test]
    fn glass_follows_the_global_alpha() {
        let mut bar = load_bar();
        // 显式指定档位与透明度，免得测试跟着用户配置一起漂。
        bar.surface = String::from("glass");
        bar.bar_alpha = 0.2;
        let tokens = Tokens::from_bar(&bar.colors);
        let fill = Material::from_bar(&bar).island(&tokens, 0.0);
        // 半透明：壁纸得能从岛屿底下透上来，否则又变回一块黑板。
        assert!(fill.a < 255, "玻璃底色不应当是不透明的");
        // 透明度完全由旋钮给出：0.2 就画成 0.2，没有额外的下限或折扣。
        assert_eq!(fill.a, (0.2_f64 * 255.0).round() as u8);
        // 掺过主色：和裸的容器色必须不是同一个颜色，否则看不出跟了主题。
        assert_ne!(fill, tokens.surface_container.with_alpha(0.2));
    }

    #[test]
    fn glass_drawer_is_a_thicker_layer_of_the_same_stock() {
        // 同料不同厚：抽屉与栏的 RGB 完全一致，只是抽屉再厚一档。
        let mut bar = load_bar();
        bar.surface = String::from("glass");
        bar.bar_alpha = 0.2;
        let tokens = Tokens::from_bar(&bar.colors);
        let material = Material::from_bar(&bar);
        let island = material.island(&tokens, 0.0);
        let drawer = material.drawer(&tokens);
        assert!(drawer.a > island.a, "抽屉必须比栏厚一档");
        assert!(drawer.a < 255, "旋钮没到顶时抽屉也不该实心");
        assert_eq!(
            (island.r, island.g, island.b),
            (drawer.r, drawer.g, drawer.b),
            "抽屉与栏必须同色系，否则层级会读成两套 UI"
        );
    }

    #[test]
    fn attached_drawer_merges_the_island_into_the_drawer() {
        // 抽屉完全附着时，栏要收成与抽屉一模一样：两块合成一整块，
        // 抽屉像是从栏里长出来的，而不是浮在它下面的一张卡。
        let mut bar = load_bar();
        bar.surface = String::from("glass");
        let tokens = Tokens::from_bar(&bar.colors);
        let material = Material::from_bar(&bar);
        assert_eq!(material.island(&tokens, 1.0), material.drawer(&tokens));
    }

    #[test]
    fn only_the_island_under_the_drawer_thickens() {
        // 抽屉只挂在一端：收光的只能是那一块，另一块还得是玻璃。整条栏一起
        // 变实，看上去就像换了套配色，而不是抽屉从栏里长出来。
        let mut bar = load_bar();
        bar.surface = String::from("glass");
        bar.bar_alpha = 0.2;
        let mut frame = frame();
        let mut state = BarState::new(MotionSpec::still());
        state.clock = String::from("12:00");
        let layout = draw(&mut frame, &bar, &state);
        state.attach_at = Some(layout.end.center_x());
        state.attached = 1.0;
        draw(&mut frame, &bar, &state);
        // 右端岛屿厚一档，左端仍按旋钮画成 0.2。
        assert!(frame.canvas.pixel(397, 16)[3] > frame.canvas.pixel(2, 16)[3]);
        assert!(frame.canvas.pixel(397, 16)[3] < 255);
    }

    #[test]
    fn tonal_raises_the_drawer_one_tone() {
        // 色调档的层级靠 tone 递进：抽屉升一档，透明度仍由旋钮给出。
        let mut bar = load_bar();
        bar.surface = String::from("tonal");
        bar.bar_alpha = 0.5;
        let tokens = Tokens::from_bar(&bar.colors);
        let material = Material::from_bar(&bar);
        let island = material.island(&tokens, 0.0);
        let drawer = material.drawer(&tokens);
        assert_eq!(island.a, (0.5_f64 * 255.0).round() as u8);
        assert!(drawer.a > island.a, "抽屉必须比栏厚一档");
        assert_ne!(island, drawer, "色调档的抽屉必须比栏高一档");
    }

    #[test]
    fn solid_keeps_the_plain_surface() {
        // 实心档不染色：栏与抽屉都用 M3 的 surface 原色，只有厚度不同。
        let mut bar = load_bar();
        bar.surface = String::from("solid");
        bar.bar_alpha = 0.3;
        let tokens = Tokens::from_bar(&bar.colors);
        let material = Material::from_bar(&bar);
        let island = material.island(&tokens, 0.0);
        assert_eq!(
            (island.r, island.g, island.b),
            (tokens.surface.r, tokens.surface.g, tokens.surface.b),
            "实心档不掺主题色"
        );
        assert_eq!(island.a, (0.3_f64 * 255.0).round() as u8);
        let drawer = material.drawer(&tokens);
        assert!(drawer.a > island.a);
    }

    #[test]
    fn date_widens_the_clock_block_inside_the_island() {
        let bar = load_bar();
        let mut state = BarState::new(MotionSpec::still());
        state.clock = String::from("12:00");

        let mut plain = frame();
        let narrow = draw(&mut plain, &bar, &state).clock.w;

        state.date = String::from("12/21");
        let mut dated = frame();
        let layout = draw(&mut dated, &bar, &state);
        // 日期与时间共用一行，时钟块至少宽出一个间距。
        assert!(layout.clock.w >= narrow + DATE_GAP);
        // 时钟居中：加宽只会向两侧对称长出去，不会挪进两端岛屿。
        assert_eq!(layout.clock.center_x(), 200.0);
        assert!(layout.clock.right() < layout.end.x);
    }

    #[test]
    fn weather_reserves_a_fixed_slot_before_data_arrives() {
        let bar = load_bar();
        let mut state = BarState::new(MotionSpec::still());
        state.clock = String::from("12:00");

        let mut empty = frame();
        let without = draw(&mut empty, &bar, &state).clock.w;

        state.set_weather(Some(Report {
            condition: Condition::Rain,
            temp: WX_TEMP_WORST,
        }));
        let mut filled = frame();
        let with = draw(&mut filled, &bar, &state).clock.w;

        // 天气到达前后中岛宽度必须一模一样：宽度在布局阶段就按最坏情况
        // 预留好了，图标与气温只是填进已经占住的格子。
        assert_eq!(without, with);
    }

    #[test]
    fn night_is_derived_from_the_clock_string() {
        assert!(is_night("23:00:00"));
        assert!(is_night("05:30"));
        assert!(!is_night("12:00:00"));
        assert!(!is_night("18:59"));
        // 解析失败时按白天处理，不至于因为空串画出月牙。
        assert!(!is_night(""));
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
        assert_eq!(layout.workspaces.len(), 2);
        assert_eq!(layout.icons.len(), 2);
        // 胶囊在起点组、图标在末端组，两组互不重叠。起点组右缘是浮点累加
        // 出来的，留半像素容差，免得最后一位舍入把边界判成越界。
        assert!(
            layout.workspaces.last().unwrap().right()
                <= layout.start.right() + 0.5
        );
        assert!(layout.icons.last().unwrap().right() <= layout.battery.x);
        assert!(layout.start.right() <= layout.end.x);
    }

    #[test]
    fn active_pill_is_filled_with_primary() {
        let bar = load_bar();
        let mut frame = frame();
        let mut state = BarState::new(MotionSpec::still());
        state.set_workspaces(vec![workspace("1", true)]);
        let layout = draw(&mut frame, &bar, &state);
        let pill = layout.workspaces[0];
        let center = frame
            .canvas
            .pixel(pill.center_x() as u32, pill.center_y() as u32);
        assert!(center[3] > 0, "激活胶囊必须有不透明底色");
    }

    #[test]
    fn idle_pills_are_shorter_than_the_active_one() {
        let bar = load_bar();
        let mut frame = frame();
        let mut state = BarState::new(MotionSpec::still());
        state.set_workspaces(vec![
            workspace("1", true),
            workspace("2", false),
            workspace("3", false),
        ]);
        let layout = draw(&mut frame, &bar, &state);
        let active = layout.workspaces[0];
        for pill in &layout.workspaces[1..] {
            assert!(
                pill.w < active.w,
                "未选中胶囊 {} 不该比选中胶囊 {} 长",
                pill.w,
                active.w
            );
            // 未选中胶囊是横向的：宽度必须大于高度，不能缩成一个竖点。
            assert!(pill.w > pill.h, "未选中胶囊应保持横向形态");
            // 只比选中项短三分之一左右，不是缩成一小截。
            let ratio = pill.w / active.w;
            assert!(
                (ratio - 2.0 / 3.0).abs() < 0.02,
                "未选中胶囊应为选中项的 2/3 长，实际 {ratio}"
            );
        }
        // 胶囊高度与状态图标的墨迹同高。
        assert_eq!(active.h, PILL_CROSS);
        // 未选中胶囊也要铺一层底色：没有文字的短胶囊全靠形状被看见。
        let idle = layout.workspaces[1];
        let center = frame
            .canvas
            .pixel(idle.center_x() as u32, idle.center_y() as u32);
        assert!(center[3] > 0, "未选中胶囊必须有不透明底色");
    }

    #[test]
    fn windows_paint_chips_after_the_start_button() {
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
        // 胶囊排在开始按钮之后，不再挨着标题文字。
        assert!(layout.windows[0].x >= layout.start_icon.right());
        // 聚焦不再铺底色（那会把状态栏的表面盖成一块实心灰），改由
        // 图标配色表达；胶囊中心一定落在图标笔画或首字母上，像素非透明即可。
        let focused = layout.windows[0];
        let pixel = frame
            .canvas
            .pixel(focused.center_x() as u32, focused.center_y() as u32);
        assert!(pixel[3] > 0, "聚焦窗口胶囊必须有不透明底色");
        assert!(layout.windows.last().unwrap().right() <= layout.start.right());
    }

    #[test]
    fn hovering_a_window_chip_tints_it() {
        let bar = load_bar();
        let mut state = BarState::new(MotionSpec::still());
        state.set_windows(vec![window(1, "code", true)]);

        let mut plain = frame();
        let layout = draw(&mut plain, &bar, &state);
        let chip = layout.windows[0];
        // 取胶囊右缘内侧、竖直中线上的点：胶囊是整圆角，靠角落的点落在
        // 圆角之外；中线上的点一定在胶囊里，又在居中图标之外。
        let probe = (chip.right() - 3.0, chip.center_y());
        let before = plain.canvas.pixel(probe.0 as u32, probe.1 as u32);

        state.set_hover(Some(Region::Window(0)));
        state.sync(std::time::Instant::now());
        let mut hovered = frame();
        let layout = draw(&mut hovered, &bar, &state);
        let after = hovered.canvas.pixel(probe.0 as u32, probe.1 as u32);
        assert_eq!(layout.windows.len(), 1);
        assert_ne!(before, after, "悬停窗口胶囊必须画出高亮底色");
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
        // 方块边长是「图标 + 6」，表面还要按 `margin_top` 的小数部分内缩半
        // 像素，所以取样点离中心留一点余量，别贴着方块下沿。
        let probe = (cell.center_x(), cell.center_y() + 7.5);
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
        let sample = clock_width(&mut text, true, scale.role(TypeRole::Body));
        for clock in ["01:02:03", "11:11:11", "19:48:59", "00:00:00"] {
            assert!(
                text.measure(clock, scale.role(TypeRole::Body))
                    <= sample + 0.01,
                "{clock} 比预留宽度还宽"
            );
        }
        // 秒开与秒关两种格式各有一套宽度，后者明显更窄。
        let short = clock_width(&mut text, false, scale.role(TypeRole::Body));
        assert!(short < sample);
    }
}
