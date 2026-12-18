//! 任务管理器视图：把采样快照画成像素。
//!
//! 绘制与命中测试共用 [`crate::layout`] 的矩形，因此两者不会漂移。这里不
//! 持有任何状态，只做「输入状态、输出像素」。

use yl_ui::icon;
use yl_ui::paint::Canvas;
use yl_ui::style::{Shape, Tokens, CHIP_ALPHA, WINDOW_ALPHA, WINDOW_GRAIN};
use yl_ui::text::TextEngine;
use yl_ui::widget::{self, WidgetState};
use yl_ui::{radius_all, Color, Feedback, FeedbackSet, Rect, TypeScale};

use crate::layout::{self, Layout};
use crate::proc::{
    human_bytes, percent_text, rate_text, Disk, Gpu, Memory, Process, Service,
    SortKey, Startup, Tab,
};

/// 行首状态点的直径。
const DOT: f32 = 6.0;
/// 指标卡内边距。
const CARD_PAD: f32 = 9.0;
/// 指标卡里标签行高度。
const CARD_LABEL_H: f32 = 12.0;
/// 指标卡里数值行高度。
const CARD_VALUE_H: f32 = 18.0;
/// 指标卡底部进度条高度。
const CARD_BAR_H: f32 = 6.0;

/// 一帧所需的全部输入。
pub struct Scene<'a> {
    pub tokens: &'a Tokens,
    pub shape: &'a Shape,
    pub scale: TypeScale,
    /// 一屏的矩形切分；与命中测试共用同一份计算。
    pub layout: Layout,
    /// 当前页签。
    pub tab: Tab,
    /// 当前页签对应的行：进程行或服务行。
    pub rows: &'a [Process],
    pub services: &'a [Service],
    /// 过滤之后的启动项行。
    pub startups: &'a [Startup],
    /// 过滤前的进程总数与线程总数。
    pub total: usize,
    pub threads: u32,
    /// 过滤前的服务总数与启动项总数。
    pub total_services: usize,
    pub total_startups: usize,
    /// 逻辑核心数。
    pub cores: usize,
    pub cpu: f32,
    pub memory: Memory,
    pub load: f32,
    pub disk: Disk,
    pub gpu: &'a Gpu,
    pub filter: &'a str,
    pub sort: SortKey,
    pub cursor: Option<usize>,
    pub scroll: f32,
    pub rows_fb: &'a FeedbackSet,
    pub chips: &'a FeedbackSet,
    pub tabs_fb: &'a FeedbackSet,
    pub close: Feedback,
    pub focus_search: bool,
    /// 状态栏右侧的操作反馈，优先于默认指标显示。
    pub message: Option<&'a str>,
    /// 采样失败时的提示，画成错误色。
    pub error: Option<&'a str>,
}

pub fn draw(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    canvas.clear(Color::TRANSPARENT);
    let bounds = canvas.bounds();
    widget::window_glass(
        canvas,
        bounds,
        scene.tokens,
        WINDOW_ALPHA,
        WINDOW_GRAIN,
    );
    draw_toolbar(canvas, text, scene);
    draw_metrics(canvas, text, scene);
    draw_tabs(canvas, text, scene);
    draw_header(canvas, text, scene);
    draw_rows(canvas, text, scene);
    draw_status(canvas, text, scene);
}

fn draw_toolbar(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;

    text.draw_ellipsized(
        canvas,
        "任务管理器",
        Rect::new(
            layout.title.x,
            layout.title.y,
            layout.title.w,
            layout.title.h,
        ),
        scene.scale.title,
        t.on_surface,
    );

    if scene.tab == Tab::Processes {
        for (index, rect) in layout.chips.iter().enumerate() {
            let Some(key) = SortKey::ALL.get(index).copied() else {
                continue;
            };
            let selected = key == scene.sort;
            let content = widget::chip(
                canvas,
                *rect,
                selected,
                WidgetState::Rest,
                t,
                scene.shape,
            );
            widget::feedback_overlay(
                canvas,
                *rect,
                radius_all(scene.shape.small.min(rect.h * 0.5)),
                t,
                scene.chips.get(index),
            );
            let color = if selected {
                t.on_primary_container
            } else {
                t.on_surface_variant
            };
            text.draw_centered(
                canvas,
                key.label(),
                content,
                scene.scale.label_small,
                color,
            );
        }
    }

    let content =
        widget::icon_button_feedback(canvas, layout.close, t, scene.close);
    icon::close(canvas, content, t.on_surface);
}

/// 指标卡的文本内容；抽成纯函数，方便不建窗口就能断言。
pub struct CardTexts {
    pub cpu: String,
    pub cpu_sub: String,
    pub memory: String,
    pub memory_sub: String,
    pub disk: String,
    pub disk_sub: String,
    pub gpu: String,
    pub gpu_sub: String,
}

pub fn card_texts(
    cpu: f32,
    memory: Memory,
    disk: &Disk,
    gpu: &Gpu,
    cores: usize,
    load: f32,
) -> CardTexts {
    let disk_value = if disk.total == 0 {
        "—".to_string()
    } else {
        percent_text(disk.used_percent())
    };
    let disk_sub = if disk.total == 0 {
        "未检测到挂载点".to_string()
    } else {
        format!(
            "读 {} · 写 {}",
            rate_text(disk.read_rate),
            rate_text(disk.write_rate)
        )
    };
    let gpu_value = match gpu.usage {
        Some(usage) => percent_text(usage),
        None => "—".to_string(),
    };
    let gpu_sub = if gpu.name.is_empty() {
        "未检测到 GPU".to_string()
    } else if gpu.available() {
        gpu.name.clone()
    } else {
        format!("{} · 无利用率", gpu.name)
    };
    CardTexts {
        cpu: percent_text(cpu),
        cpu_sub: format!("{cores} 核 · 负载 {load:.2}"),
        memory: percent_text(memory.used_percent()),
        memory_sub: format!(
            "{} / {}",
            human_bytes(memory.used()),
            human_bytes(memory.total)
        ),
        disk: disk_value,
        disk_sub,
        gpu: gpu_value,
        gpu_sub,
    }
}

fn draw_metrics(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let cards = card_texts(
        scene.cpu,
        scene.memory,
        &scene.disk,
        scene.gpu,
        scene.cores,
        scene.load,
    );
    let memory_ratio = scene.memory.used_percent() / 100.0;
    let disk_ratio = scene.disk.used_percent() / 100.0;
    let gpu_ratio = scene.gpu.usage.unwrap_or(0.0) / 100.0;
    let entries: [(&str, &str, &str, f32); 4] = [
        ("CPU", &cards.cpu, &cards.cpu_sub, scene.cpu / 100.0),
        ("内存", &cards.memory, &cards.memory_sub, memory_ratio),
        ("磁盘", &cards.disk, &cards.disk_sub, disk_ratio),
        ("GPU", &cards.gpu, &cards.gpu_sub, gpu_ratio),
    ];
    for (rect, (label, value, sub, ratio)) in
        scene.layout.metric_cards.iter().zip(entries)
    {
        metric_card(canvas, text, scene, *rect, label, value, sub, ratio);
    }
}

#[allow(clippy::too_many_arguments)]
fn metric_card(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
    rect: Rect,
    label: &str,
    value: &str,
    sub: &str,
    ratio: f32,
) {
    let t = scene.tokens;
    let content = widget::card(canvas, rect, t, scene.shape, 1, true, CARD_PAD);
    if content.w <= 0.0 || content.h <= 0.0 {
        return;
    }
    let caption = scene.scale.caption;
    let label_rect =
        Rect::new(content.x, content.y, content.w, CARD_LABEL_H.min(content.h));
    text.draw_ellipsized(
        canvas,
        label,
        label_rect,
        caption,
        t.on_surface_variant,
    );

    let sub_width = text.measure(sub, caption);
    let sub_rect = Rect::new(
        (content.right() - sub_width).max(label_rect.x),
        label_rect.y,
        sub_width.min(content.w),
        label_rect.h,
    );
    text.draw_ellipsized(
        canvas,
        sub,
        sub_rect,
        caption,
        t.on_surface_variant.fade(0.72),
    );

    let value_y = content.y + CARD_LABEL_H;
    let value_h = CARD_VALUE_H.min((content.bottom() - value_y).max(0.0));
    if value_h > 0.0 {
        text.draw_ellipsized(
            canvas,
            value,
            Rect::new(content.x, value_y, content.w, value_h),
            scene.scale.headline,
            t.on_surface,
        );
    }

    let bar_h = CARD_BAR_H.min(content.h);
    widget::progress(
        canvas,
        Rect::new(
            content.x,
            (content.bottom() - bar_h).max(content.y),
            content.w,
            bar_h,
        ),
        ratio.clamp(0.0, 1.0),
        t,
    );
}

fn draw_tabs(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    if layout.tab_ctrl.w <= 0.0 || layout.tab_ctrl.h <= 0.0 {
        return;
    }
    let selected = scene.tab.index();
    widget::segmented(
        canvas,
        layout.tab_ctrl,
        Tab::ALL.len(),
        selected,
        t,
        scene.shape,
    );
    for (index, rect) in layout.tab_items.iter().enumerate() {
        widget::feedback_overlay(
            canvas,
            *rect,
            radius_all(scene.shape.pill(rect.h)),
            t,
            scene.tabs_fb.get(index),
        );
        let Some(tab) = Tab::ALL.get(index).copied() else {
            continue;
        };
        let color = if index == selected {
            t.on_primary_container
        } else {
            t.on_surface_variant
        };
        text.draw_centered(
            canvas,
            tab.label(),
            *rect,
            scene.scale.label_small,
            color,
        );
    }

    let hint_rect = Rect::new(
        layout.tab_ctrl.right() + layout::GAP,
        layout.tabs.y,
        (layout.tabs.w - layout.tab_ctrl.right() - layout::PAD - layout::GAP)
            .max(0.0),
        layout.tabs.h,
    );
    if hint_rect.w > 0.0 {
        let hint = match scene.tab {
            Tab::Processes => "右键结束进程 · Ctrl+Tab 切换",
            Tab::Services => "右键查看详情 · Ctrl+Tab 切换",
            Tab::Startups => "右键启用 / 禁用 · Ctrl+Tab 切换",
        };
        text.draw_ellipsized(
            canvas,
            hint,
            hint_rect,
            scene.scale.caption,
            t.on_surface_variant.fade(0.6),
        );
    }
}

fn draw_header(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;

    widget::divider(
        canvas,
        Rect::new(0.0, layout.header.bottom() - 0.5, layout.header.w, 1.0),
        t,
    );

    match scene.tab {
        Tab::Processes => draw_process_header(canvas, text, scene),
        Tab::Services => {
            let columns = layout.service_columns;
            plain_label(canvas, text, columns.name, "单元", scene);
            plain_label(canvas, text, columns.desc, "描述", scene);
            plain_label(canvas, text, columns.active, "状态", scene);
            plain_label(canvas, text, columns.sub, "子状态", scene);
        }
        Tab::Startups => {
            let columns = layout.service_columns;
            plain_label(canvas, text, columns.name, "名称", scene);
            plain_label(canvas, text, columns.desc, "命令", scene);
            plain_label(canvas, text, columns.active, "状态", scene);
            plain_label(canvas, text, columns.sub, "来源", scene);
        }
    }
}

fn draw_process_header(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
) {
    let t = scene.tokens;
    let columns = scene.layout.columns;
    let size = scene.scale.caption;

    label(
        canvas,
        text,
        columns.name,
        "名称",
        size,
        scene,
        SortKey::Name,
    );
    label(canvas, text, columns.pid, "PID", size, scene, SortKey::Pid);
    label(canvas, text, columns.cpu, "CPU", size, scene, SortKey::Cpu);
    label(
        canvas,
        text,
        columns.mem,
        "内存",
        size,
        scene,
        SortKey::Memory,
    );
    text.draw_ellipsized(
        canvas,
        "状态",
        Rect::new(
            columns.state.x,
            columns.state.y,
            columns.state.w,
            columns.state.h,
        ),
        size,
        t.on_surface_variant,
    );
}

fn plain_label(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    column: Rect,
    value: &str,
    scene: &Scene,
) {
    text.draw_ellipsized(
        canvas,
        value,
        column,
        scene.scale.caption,
        scene.tokens.on_surface_variant,
    );
}

fn label(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    column: Rect,
    text_value: &str,
    size: f32,
    scene: &Scene,
    key: SortKey,
) {
    let active = scene.sort == key;
    let color = if active {
        scene.tokens.primary
    } else {
        scene.tokens.on_surface_variant
    };
    let width = text.measure(text_value, size);
    let baseline =
        column.y + (column.h + text.ascent(size) - text.descent(size)) * 0.5;
    text.draw(canvas, text_value, column.x, baseline, size, color);
    if active {
        let arrow = Rect::new(column.x + width + 5.0, column.y, 10.0, column.h);
        let direction = match key {
            SortKey::Cpu | SortKey::Memory => (0.0, 1.0),
            _ => (0.0, -1.0),
        };
        icon::chevron_dir(canvas, arrow, direction, color);
    }
}

fn draw_rows(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let layout = &scene.layout;
    if layout.content.h <= 0.0 {
        return;
    }
    match scene.tab {
        Tab::Processes => draw_process_rows(canvas, text, scene),
        Tab::Services => draw_service_rows(canvas, text, scene),
        Tab::Startups => draw_startup_rows(canvas, text, scene),
    }
}

fn draw_empty(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
    hint: &str,
) {
    let layout = &scene.layout;
    let icon_rect = widget::empty_state(canvas, layout.content, scene.tokens);
    icon::list_view(
        canvas,
        icon_rect.shrink(icon_rect.w * 0.22),
        scene.tokens.on_surface_variant,
    );
    let hint_rect = Rect::new(
        layout.content.x,
        icon_rect.bottom() + 12.0,
        layout.content.w,
        20.0,
    );
    text.draw_centered(
        canvas,
        hint,
        hint_rect,
        scene.scale.body,
        scene.tokens.on_surface_variant,
    );
}

fn draw_process_rows(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
) {
    let layout = &scene.layout;
    if scene.rows.is_empty() {
        let hint = if scene.filter.is_empty() {
            "没有可显示的进程"
        } else {
            "没有匹配的进程"
        };
        draw_empty(canvas, text, scene, hint);
        return;
    }

    let visible = layout::visible_rows(layout);
    let start = scene.scroll.floor().max(0.0) as usize;
    let end = (start + visible + 1).min(scene.rows.len());
    canvas.set_clip(Some(layout.content));
    for index in start..end {
        let row = layout::row_rect(layout, index, scene.scroll);
        if row.bottom() <= layout.content.y || row.y >= layout.content.bottom()
        {
            continue;
        }
        draw_process_row(canvas, text, scene, index, row);
    }
    canvas.set_clip(None);
}

fn draw_process_row(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
    index: usize,
    row: Rect,
) {
    let Some(process) = scene.rows.get(index) else {
        return;
    };
    let t = scene.tokens;
    let selected = scene.cursor == Some(index);
    if selected {
        canvas.fill_rounded_rect(
            row,
            radius_all(scene.shape.small),
            t.primary_container,
        );
    }
    let content = widget::list_row_feedback(
        canvas,
        row,
        t,
        scene.shape,
        scene.rows_fb.get(index),
    );
    let on = if selected {
        t.on_primary_container
    } else {
        t.on_surface
    };
    let variant = if selected {
        t.on_primary_container.fade(0.78)
    } else {
        t.on_surface_variant
    };
    let cells = layout::cells(&scene.layout.columns, row);
    let size = scene.scale.label_small;

    let dot = Rect::new(content.x, cells.name.center_y() - DOT * 0.5, DOT, DOT);
    icon::dot(canvas, dot, state_color(process, selected, t));
    let name_rect = Rect::new(
        dot.right() + 8.0,
        cells.name.y,
        (cells.name.right() - dot.right() - 8.0).max(0.0),
        cells.name.h,
    );
    text.draw_ellipsized(canvas, &process.name, name_rect, size, on);

    let baseline = cells.pid.y
        + (cells.pid.h + text.ascent(size) - text.descent(size)) * 0.5;
    text.draw_mono(
        canvas,
        &process.pid.to_string(),
        cells.pid.x,
        baseline,
        size,
        variant,
        true,
    );

    let cpu_text = layout::cpu_text(cells.cpu);
    text.draw_ellipsized(
        canvas,
        &percent_text(process.cpu),
        cpu_text,
        size,
        variant,
    );
    widget::progress(
        canvas,
        layout::cpu_bar(cells.cpu),
        process.cpu / 100.0,
        t,
    );

    text.draw_ellipsized(
        canvas,
        &human_bytes(process.rss),
        cells.mem,
        size,
        variant,
    );
    text.draw_ellipsized(
        canvas,
        process.state_label(),
        cells.state,
        size,
        variant,
    );
}

fn draw_service_rows(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
) {
    let layout = &scene.layout;
    if scene.services.is_empty() {
        let hint = if scene.filter.is_empty() {
            "没有可显示的服务"
        } else {
            "没有匹配的服务"
        };
        draw_empty(canvas, text, scene, hint);
        return;
    }

    let visible = layout::visible_rows(layout);
    let start = scene.scroll.floor().max(0.0) as usize;
    let end = (start + visible + 1).min(scene.services.len());
    canvas.set_clip(Some(layout.content));
    for index in start..end {
        let row = layout::row_rect(layout, index, scene.scroll);
        if row.bottom() <= layout.content.y || row.y >= layout.content.bottom()
        {
            continue;
        }
        draw_service_row(canvas, text, scene, index, row);
    }
    canvas.set_clip(None);
}

fn draw_service_row(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
    index: usize,
    row: Rect,
) {
    let Some(service) = scene.services.get(index) else {
        return;
    };
    let t = scene.tokens;
    let selected = scene.cursor == Some(index);
    if selected {
        canvas.fill_rounded_rect(
            row,
            radius_all(scene.shape.small),
            t.primary_container,
        );
    }
    let content = widget::list_row_feedback(
        canvas,
        row,
        t,
        scene.shape,
        scene.rows_fb.get(index),
    );
    let on = if selected {
        t.on_primary_container
    } else {
        t.on_surface
    };
    let variant = if selected {
        t.on_primary_container.fade(0.78)
    } else {
        t.on_surface_variant
    };
    let cells = layout::service_cells(&scene.layout.service_columns, row);
    let size = scene.scale.label_small;

    let dot = Rect::new(content.x, cells.name.center_y() - DOT * 0.5, DOT, DOT);
    icon::dot(canvas, dot, service_color(&service.active, selected, t));
    let name_rect = Rect::new(
        dot.right() + 8.0,
        cells.name.y,
        (cells.name.right() - dot.right() - 8.0).max(0.0),
        cells.name.h,
    );
    text.draw_ellipsized(canvas, &service.name, name_rect, size, on);
    text.draw_ellipsized(
        canvas,
        &service.description,
        cells.desc,
        size,
        variant,
    );
    text.draw_ellipsized(
        canvas,
        &service.active,
        cells.active,
        size,
        service_color(&service.active, selected, t),
    );
    text.draw_ellipsized(canvas, &service.sub, cells.sub, size, variant);
}

fn draw_startup_rows(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
) {
    let layout = &scene.layout;
    if scene.startups.is_empty() {
        let hint = if scene.filter.is_empty() {
            "没有可显示的启动项"
        } else {
            "没有匹配的启动项"
        };
        draw_empty(canvas, text, scene, hint);
        return;
    }

    let visible = layout::visible_rows(layout);
    let start = scene.scroll.floor().max(0.0) as usize;
    let end = (start + visible + 1).min(scene.startups.len());
    canvas.set_clip(Some(layout.content));
    for index in start..end {
        let row = layout::row_rect(layout, index, scene.scroll);
        if row.bottom() <= layout.content.y || row.y >= layout.content.bottom()
        {
            continue;
        }
        draw_startup_row(canvas, text, scene, index, row);
    }
    canvas.set_clip(None);
}

fn draw_startup_row(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    scene: &Scene,
    index: usize,
    row: Rect,
) {
    let Some(startup) = scene.startups.get(index) else {
        return;
    };
    let t = scene.tokens;
    let selected = scene.cursor == Some(index);
    if selected {
        canvas.fill_rounded_rect(
            row,
            radius_all(scene.shape.small),
            t.primary_container,
        );
    }
    let content = widget::list_row_feedback(
        canvas,
        row,
        t,
        scene.shape,
        scene.rows_fb.get(index),
    );
    let on = if selected {
        t.on_primary_container
    } else {
        t.on_surface
    };
    let variant = if selected {
        t.on_primary_container.fade(0.78)
    } else {
        t.on_surface_variant
    };
    let cells = layout::service_cells(&scene.layout.service_columns, row);
    let size = scene.scale.label_small;

    let dot = Rect::new(content.x, cells.name.center_y() - DOT * 0.5, DOT, DOT);
    icon::dot(canvas, dot, startup_color(startup.enabled, selected, t));
    let name_rect = Rect::new(
        dot.right() + 8.0,
        cells.name.y,
        (cells.name.right() - dot.right() - 8.0).max(0.0),
        cells.name.h,
    );
    text.draw_ellipsized(canvas, &startup.name, name_rect, size, on);
    text.draw_ellipsized(canvas, &startup.exec, cells.desc, size, variant);
    text.draw_ellipsized(
        canvas,
        startup.state_label(),
        cells.active,
        size,
        startup_color(startup.enabled, selected, t),
    );
    text.draw_ellipsized(
        canvas,
        startup.source.label(),
        cells.sub,
        size,
        variant,
    );
}

fn startup_color(enabled: bool, selected: bool, t: &Tokens) -> Color {
    let base = if enabled {
        t.primary
    } else {
        t.on_surface_variant.fade(0.55)
    };
    if selected {
        t.on_primary_container.fade(0.7)
    } else {
        base
    }
}

fn startup_counts(startups: &[Startup]) -> (usize, usize) {
    let enabled = startups.iter().filter(|item| item.enabled).count();
    (enabled, startups.len() - enabled)
}

fn state_color(process: &Process, selected: bool, t: &Tokens) -> Color {
    let base = match process.state {
        'R' => t.primary,
        'Z' => t.error,
        'D' => t.tertiary,
        'T' => t.secondary,
        _ => t.on_surface_variant.fade(0.6),
    };
    if selected {
        t.on_primary_container.fade(0.7)
    } else {
        base
    }
}

fn service_color(active: &str, selected: bool, t: &Tokens) -> Color {
    let base = match active {
        "active" => t.primary,
        "failed" => t.error,
        "activating" | "reloading" | "deactivating" => t.tertiary,
        _ => t.on_surface_variant.fade(0.75),
    };
    if selected {
        t.on_primary_container.fade(0.7)
    } else {
        base
    }
}

fn active_counts(services: &[Service]) -> (usize, usize) {
    let active = services
        .iter()
        .filter(|service| service.active == "active")
        .count();
    let failed = services
        .iter()
        .filter(|service| service.active == "failed")
        .count();
    (active, failed)
}

fn draw_status(canvas: &mut Canvas, text: &mut TextEngine, scene: &Scene) {
    let t = scene.tokens;
    let layout = &scene.layout;
    let status = layout.status;
    if status.h <= 0.0 {
        return;
    }
    widget::divider(
        canvas,
        Rect::new(status.x, status.y - 0.5, status.w, 1.0),
        t,
    );

    let size = scene.scale.caption;
    let mid = status.center_x();
    let left = Rect::new(
        status.x + layout::PAD,
        status.y,
        mid - layout::PAD,
        status.h,
    );
    let right = Rect::new(
        mid,
        status.y,
        (status.w - mid - layout::PAD).max(0.0),
        status.h,
    );

    let count_text = match scene.tab {
        Tab::Processes => {
            if scene.filter.is_empty() {
                format!("{} 个进程 · {} 个线程", scene.total, scene.threads)
            } else {
                format!(
                    "{}/{} 个进程 · {} 个线程",
                    scene.rows.len(),
                    scene.total,
                    scene.threads
                )
            }
        }
        Tab::Services => {
            let (active, failed) = active_counts(scene.services);
            if scene.filter.is_empty() {
                format!(
                    "{} 个服务 · {} 个活跃 · {} 个失败",
                    scene.total_services, active, failed
                )
            } else {
                format!(
                    "{}/{} 个服务 · {} 个活跃",
                    scene.services.len(),
                    scene.total_services,
                    active
                )
            }
        }
        Tab::Startups => {
            let (enabled, disabled) = startup_counts(scene.startups);
            if scene.filter.is_empty() {
                format!(
                    "{} 个启动项 · {} 个已启用 · {} 个已禁用",
                    scene.total_startups, enabled, disabled
                )
            } else {
                format!(
                    "{}/{} 个启动项 · {} 个已启用",
                    scene.startups.len(),
                    scene.total_startups,
                    enabled
                )
            }
        }
    };
    text.draw_ellipsized(canvas, &count_text, left, size, t.on_surface_variant);

    let (value, color) = if let Some(error) = scene.error {
        (error.to_string(), t.error)
    } else if let Some(message) = scene.message {
        (message.to_string(), t.on_surface)
    } else {
        match scene.tab {
            Tab::Processes => (
                format!(
                    "CPU {} · 内存 {} / {} · 负载 {:.2}",
                    percent_text(scene.cpu),
                    human_bytes(scene.memory.used()),
                    human_bytes(scene.memory.total),
                    scene.load
                ),
                t.on_surface_variant,
            ),
            Tab::Services => {
                let (active, failed) = active_counts(scene.services);
                let color = if failed > 0 {
                    t.error
                } else {
                    t.on_surface_variant
                };
                (format!("活跃 {active} · 失败 {failed}"), color)
            }
            Tab::Startups => {
                let (enabled, disabled) = startup_counts(scene.startups);
                let color = if disabled > 0 {
                    t.on_surface_variant
                } else {
                    t.primary
                };
                (format!("已启用 {enabled} · 已禁用 {disabled}"), color)
            }
        }
    };
    let width = text.measure(&value, size);
    let rect = Rect::new(
        (right.right() - width).max(right.x),
        right.y,
        width.min(right.w),
        right.h,
    );
    text.draw_ellipsized(canvas, &value, rect, size, color);

    if scene.focus_search {
        widget::divider(
            canvas,
            Rect::new(0.0, status.bottom() - 1.0, status.w, 1.0),
            t,
        );
        let hint = "输入名称过滤 · Esc 清空";
        let hint_rect = Rect::new(
            mid,
            status.y,
            (status.w - mid - layout::PAD).max(0.0),
            status.h,
        );
        text.draw_ellipsized(
            canvas,
            hint,
            hint_rect,
            size,
            t.on_surface_variant.fade(0.7),
        );
    }

    if !scene.filter.is_empty() && !scene.focus_search {
        let chip = Rect::new(
            status.x + layout::PAD + text.measure(&count_text, size) + 8.0,
            status.center_y() - 10.0,
            0.0,
            20.0,
        );
        let width = text.measure(scene.filter, size) + 16.0;
        let chip = Rect::new(chip.x, chip.y, width, chip.h);
        canvas.fill_rounded_rect(
            chip,
            radius_all(chip.h * 0.5),
            t.surface_high.with_alpha(CHIP_ALPHA),
        );
        let inner =
            Rect::new(chip.x + 8.0, chip.y, (chip.w - 16.0).max(0.0), chip.h);
        text.draw_ellipsized(canvas, scene.filter, inner, size, t.on_surface);
    }
}

/// 采样数据的纯文本摘要，供调试与单测断言。
pub fn summary(rows: &[Process], memory: Memory) -> String {
    format!(
        "{} 个进程 · 内存 {}",
        rows.len(),
        human_bytes(memory.used())
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proc::{Disk, Gpu, Process, Service, Startup, StartupSource};

    fn process(pid: i32, name: &str, state: char) -> Process {
        Process {
            pid,
            name: name.to_string(),
            command: String::new(),
            state,
            ticks: 0,
            rss: 1024 * 1024,
            threads: 1,
            cpu: 10.0,
            mem: 1.0,
        }
    }

    fn memory(total: u64, available: u64) -> Memory {
        Memory { total, available }
    }

    #[test]
    fn summary_reports_counts_and_memory() {
        let rows = vec![process(1, "a", 'S'), process(2, "b", 'R')];
        let text = summary(&rows, memory(8 * 1024 * 1024, 6 * 1024 * 1024));
        assert!(text.contains("2 个进程"));
        assert!(text.contains("2.0 MB"));
    }

    #[test]
    fn state_colors_follow_process_state() {
        let tokens =
            Tokens::from_palette(&yl_ui::palette_from(&yl_ui::load_config()));
        let running = process(1, "run", 'R');
        assert_eq!(state_color(&running, false, &tokens), tokens.primary);
        let zombie = process(2, "z", 'Z');
        assert_eq!(state_color(&zombie, false, &tokens), tokens.error);
        assert_eq!(
            state_color(&running, true, &tokens),
            tokens.on_primary_container.fade(0.7)
        );
    }

    #[test]
    fn service_colors_follow_active_state() {
        let tokens =
            Tokens::from_palette(&yl_ui::palette_from(&yl_ui::load_config()));
        assert_eq!(service_color("active", false, &tokens), tokens.primary);
        assert_eq!(service_color("failed", false, &tokens), tokens.error);
        assert_eq!(
            service_color("activating", false, &tokens),
            tokens.tertiary
        );
        assert_eq!(
            service_color("inactive", true, &tokens),
            tokens.on_primary_container.fade(0.7)
        );
    }

    #[test]
    fn card_texts_render_metrics_with_fallbacks() {
        let disk = Disk {
            mount: "/".to_string(),
            total: 100,
            available: 40,
            read_rate: 1024,
            write_rate: 2048,
        };
        let gpu = Gpu {
            name: "vmwgfx".to_string(),
            usage: Some(12.0),
            vram_used: None,
            vram_total: None,
        };
        let texts = card_texts(
            37.0,
            memory(8 * 1024 * 1024, 6 * 1024 * 1024),
            &disk,
            &gpu,
            4,
            1.25,
        );
        assert_eq!(texts.cpu, "37.0%");
        assert!(texts.cpu_sub.contains("4 核"));
        assert_eq!(texts.memory, "25.0%");
        assert!(texts.memory_sub.contains("2.0 MB"));
        assert_eq!(texts.disk, "60.0%");
        assert!(texts.disk_sub.contains("读 1.0 KB/s"));
        assert_eq!(texts.gpu, "12.0%");
        assert_eq!(texts.gpu_sub, "vmwgfx");
    }

    #[test]
    fn card_texts_fall_back_when_unavailable() {
        let texts = card_texts(
            0.0,
            Memory::default(),
            &Disk::default(),
            &Gpu::default(),
            1,
            0.0,
        );
        assert_eq!(texts.disk, "—");
        assert_eq!(texts.gpu, "—");
        assert_eq!(texts.gpu_sub, "未检测到 GPU");
        assert_eq!(texts.memory, "0.0%");
    }

    /// 两个像素差得够远，才说明那里确实画了东西，而不是同一层玻璃底。
    fn differs(a: [u8; 4], b: [u8; 4]) -> bool {
        a.iter()
            .zip(b.iter())
            .map(|(x, y)| (*x as i32 - *y as i32).abs())
            .sum::<i32>()
            > 8
    }

    fn render(
        tab: Tab,
        rows: &[Process],
        services: &[Service],
        startups: &[Startup],
    ) -> Canvas {
        let config = yl_ui::load_config();
        let tokens = Tokens::from_palette(&yl_ui::palette_from(&config));
        let shape =
            Shape::from_bar(config.bar.island_radius, config.bar.chip_radius);
        let spec = yl_ui::MotionSpec::from_config(&config.motion);
        let rows_fb = FeedbackSet::new(spec);
        let chips = FeedbackSet::new(spec);
        let tabs_fb = FeedbackSet::new(spec);
        let chip_count = match tab {
            Tab::Processes => SortKey::ALL.len(),
            Tab::Services | Tab::Startups => 0,
        };
        let layout = layout::compute(880.0, 660.0, chip_count);
        let disk = Disk {
            mount: "/".to_string(),
            total: 100,
            available: 40,
            read_rate: 1024,
            write_rate: 2048,
        };
        let gpu = Gpu {
            name: "vmwgfx".to_string(),
            usage: None,
            vram_used: None,
            vram_total: None,
        };
        let memory = memory(8 * 1024 * 1024, 6 * 1024 * 1024);
        let scene = Scene {
            tokens: &tokens,
            shape: &shape,
            scale: TypeScale::from_base(config.bar.font_size),
            layout,
            tab,
            rows,
            services,
            startups,
            total: rows.len(),
            threads: rows.len() as u32,
            total_services: services.len(),
            total_startups: startups.len(),
            cores: 4,
            cpu: 42.0,
            memory,
            load: 0.5,
            disk,
            gpu: &gpu,
            filter: "",
            sort: SortKey::Cpu,
            cursor: Some(0),
            scroll: 0.0,
            rows_fb: &rows_fb,
            chips: &chips,
            tabs_fb: &tabs_fb,
            close: Feedback::default(),
            focus_search: false,
            message: None,
            error: None,
        };
        let mut canvas = Canvas::new(880, 660);
        let mut text = TextEngine::new(&config.bar.font, &config.term.font);
        draw(&mut canvas, &mut text, &scene);
        canvas
    }

    #[test]
    fn render_paints_metrics_tabs_and_rows() {
        let rows = vec![process(1, "alpha", 'R'), process(2, "beta", 'S')];
        let canvas = render(Tab::Processes, &rows, &[], &[]);

        let layout = layout::compute(880.0, 660.0, SortKey::ALL.len());
        for rect in &layout.metric_cards {
            let (cx, cy) = rect.center();
            let gap_x = rect.right() + layout::GAP * 0.5;
            let gap = canvas.pixel(gap_x as u32, cy as u32);
            assert!(
                differs(canvas.pixel(cx as u32, cy as u32), gap),
                "指标卡 {rect:?} 没画出来"
            );
        }

        let selected = layout.tab_items[Tab::Processes.index()];
        let other = layout.tab_items[Tab::Services.index()];
        let (sx, sy) = selected.center();
        let (ox, oy) = other.center();
        assert!(
            differs(
                canvas.pixel(sx as u32, sy as u32),
                canvas.pixel(ox as u32, oy as u32)
            ),
            "页签选中态没有区分"
        );

        let first = layout::row_rect(&layout, 0, 0.0);
        let second = layout::row_rect(&layout, 1, 0.0);
        assert!(
            differs(
                canvas.pixel(first.center_x() as u32, first.center_y() as u32),
                canvas
                    .pixel(second.center_x() as u32, second.center_y() as u32)
            ),
            "选中行没有高亮"
        );
    }

    #[test]
    fn render_services_tab_draws_rows() {
        let services = vec![
            Service {
                name: "yl.service".to_string(),
                load: "loaded".to_string(),
                active: "active".to_string(),
                sub: "running".to_string(),
                description: "yl 守护".to_string(),
            },
            Service {
                name: "broken.service".to_string(),
                load: "loaded".to_string(),
                active: "failed".to_string(),
                sub: "failed".to_string(),
                description: "坏掉的服务".to_string(),
            },
        ];
        let canvas = render(Tab::Services, &[], &services, &[]);
        let layout = layout::compute(880.0, 660.0, 0);
        let first = layout::row_rect(&layout, 0, 0.0);
        let third = layout::row_rect(&layout, 2, 0.0);
        assert!(
            differs(
                canvas.pixel(first.center_x() as u32, first.center_y() as u32),
                canvas.pixel(third.center_x() as u32, third.center_y() as u32)
            ),
            "服务页签没有画出行"
        );
    }

    #[test]
    fn render_empty_services_shows_placeholder() {
        let canvas = render(Tab::Services, &[], &[], &[]);
        let layout = layout::compute(880.0, 660.0, 0);
        let mid = layout.content.center();
        let corner = (layout.content.x + 4.0, layout.content.y + 4.0);
        assert!(
            differs(
                canvas.pixel(mid.0 as u32, mid.1 as u32),
                canvas.pixel(corner.0 as u32, corner.1 as u32)
            ),
            "空态没有画出来"
        );
    }

    #[test]
    fn render_startups_tab_draws_rows() {
        let startups = vec![
            Startup {
                name: "输入法".to_string(),
                exec: "ibus-daemon -drx".to_string(),
                enabled: true,
                source: StartupSource::User,
                ..Startup::default()
            },
            Startup {
                name: "同步工具".to_string(),
                exec: "sync-tool".to_string(),
                enabled: false,
                source: StartupSource::System,
                ..Startup::default()
            },
        ];
        let canvas = render(Tab::Startups, &[], &[], &startups);
        let layout = layout::compute(880.0, 660.0, 0);
        let first = layout::row_rect(&layout, 0, 0.0);
        let third = layout::row_rect(&layout, 2, 0.0);
        assert!(
            differs(
                canvas.pixel(first.center_x() as u32, first.center_y() as u32),
                canvas.pixel(third.center_x() as u32, third.center_y() as u32)
            ),
            "启动项页签没有画出行"
        );
        let cells = layout::service_cells(&layout.service_columns, first);
        assert!(
            differs(
                canvas.pixel(
                    cells.active.center_x() as u32,
                    cells.active.center_y() as u32
                ),
                canvas.pixel(third.center_x() as u32, third.center_y() as u32)
            ),
            "状态列没有画出来"
        );
    }

    #[test]
    fn startup_counts_split_enabled_and_disabled() {
        let make = |enabled: bool| Startup {
            enabled,
            ..Startup::default()
        };
        let startups = vec![make(true), make(false), make(true)];
        assert_eq!(startup_counts(&startups), (2, 1));
    }

    #[test]
    fn active_counts_split_services() {
        let make = |active: &str| Service {
            active: active.to_string(),
            ..Service::default()
        };
        let services = vec![make("active"), make("failed"), make("inactive")];
        assert_eq!(active_counts(&services), (1, 1));
    }
}
