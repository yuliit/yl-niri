//! 把屏幕模型画成像素。
//!
//! 绘制严格按「先铺背景、再画字形、最后画光标与滚动条」的顺序，同一行里
//! 相邻同色格子合并成一次矩形填充，避免每个字符都刷一遍像素。
//!
//! 单元格宽度取自等宽字体的 `M` 前进宽度，高度取自行高；这两者是终端布局
//! 的唯一来源——PTY 的列数、鼠标命中的格子、选区边界全部由它们推导，
//! 因此不会出现「字在左、光标在右」的错位。

use yl_core::generated::TermColors;
use yl_core::Rgb;
use yl_ui::{radius_all, Canvas, Color, Rect, TextEngine};

use crate::grid::{flags, Cell, Grid, PenColor};
use crate::select::{Point, Selection};

/// 终端配色解析后的结果。
#[derive(Clone, Debug)]
pub struct Palette {
    pub foreground: Color,
    pub background: Color,
    pub cursor: Color,
    pub cursor_text: Color,
    pub selection_bg: Color,
    pub selection_fg: Color,
    ansi: [Color; 16],
}

impl Palette {
    pub fn from(colors: &TermColors, opacity: f64) -> Self {
        let mut ansi = [Color::BLACK; 16];
        for (index, slot) in ansi.iter_mut().enumerate() {
            *slot = Color::from_rgb(colors.ansi(index));
        }
        Self {
            foreground: Color::from_rgb(colors.foreground()),
            background: Color::from_rgb(colors.background())
                .with_alpha(opacity),
            cursor: Color::hex(&colors.cursor),
            cursor_text: Color::hex(&colors.cursor_text),
            selection_bg: Color::hex(&colors.selection_background),
            selection_fg: Color::hex(&colors.selection_foreground),
            ansi,
        }
    }

    /// ANSI 256 色：0–15 走派生色位，16–231 是 6×6×6 立方，232–255 是灰阶。
    pub fn indexed(&self, index: u8) -> Color {
        match index {
            0..=15 => self.ansi[index as usize],
            16..=231 => {
                let levels = [0u8, 95, 135, 175, 215, 255];
                let value = index as usize - 16;
                let r = levels[value / 36];
                let g = levels[(value / 6) % 6];
                let b = levels[value % 6];
                Color::rgb(r, g, b)
            }
            _ => {
                let level = 8 + (index as usize - 232) * 10;
                let level = level.min(255) as u8;
                Color::rgb(level, level, level)
            }
        }
    }

    fn resolve(&self, color: PenColor, fallback: Color) -> Color {
        match color {
            PenColor::Default => fallback,
            PenColor::Indexed(index) => self.indexed(index),
            PenColor::Rgb(r, g, b) => Color::rgb(r, g, b),
        }
    }
}

/// 单元格几何：所有布局与命中都以它为准。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Renderer {
    pub cell_w: f32,
    pub cell_h: f32,
    pub font_size: f32,
    ascent: f32,
    descent: f32,
}

impl Renderer {
    pub fn new(text: &mut TextEngine, font_size: u32) -> Self {
        let size = font_size.max(6) as f32;
        Self {
            cell_w: text.mono_advance(size).max(1.0),
            cell_h: text.line_height(size).max(1.0),
            font_size: size,
            ascent: text.ascent(size),
            descent: text.descent(size),
        }
    }

    /// 指定区域能放多少列、多少行。
    pub fn grid_size(&self, area: Rect) -> (usize, usize) {
        let cols = (area.w / self.cell_w).floor().max(1.0) as usize;
        let rows = (area.h / self.cell_h).floor().max(1.0) as usize;
        (cols, rows)
    }

    /// 第 `row` 行的基线位置。
    fn baseline(&self, top: f32, row: usize) -> f32 {
        top + row as f32 * self.cell_h
            + (self.cell_h + self.ascent - self.descent) * 0.5
    }
}

/// 视图状态：滚动偏移、选区、光标形状。
#[derive(Clone, Debug, Default)]
pub struct View {
    /// 向上滚进历史的行数。
    pub scroll: usize,
    pub selection: Option<Selection>,
    /// 光标是否用块状（false 时用 2px 竖线）。
    pub block_cursor: bool,
}

/// 一帧的绘制入口，返回实际铺满的区域（用于命中与滚动条）。
pub fn draw(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    grid: &Grid,
    palette: &Palette,
    renderer: &Renderer,
    view: &View,
    area: Rect,
) -> Rect {
    canvas.clear(palette.background);
    draw_body(canvas, text, grid, palette, renderer, view, area, true)
}

/// 只画内容、不铺整块底色：一窗多窗格时底色由外层统一铺好。
///
/// `cursor` 控制是否画光标——只有获得焦点的窗格才该有光标。
#[allow(clippy::too_many_arguments)]
pub fn draw_body(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    grid: &Grid,
    palette: &Palette,
    renderer: &Renderer,
    view: &View,
    area: Rect,
    cursor: bool,
) -> Rect {
    // 终端网格直接铺在整窗表面（`widget::window_glass`）之上，
    // 不再额外叠底，否则会和整窗底色打架。
    let (cols, rows) = renderer.grid_size(area);
    let cols = cols.min(grid.cols());
    let rows = rows.min(grid.rows());
    let scroll = view.scroll.min(grid.scrollback_len());

    for row in 0..rows {
        let Some(cells) = grid.display_line(row, scroll) else {
            break;
        };
        let line_index = match grid.display_index(row, scroll) {
            Some(index) => index,
            None => break,
        };
        let y = area.y + row as f32 * renderer.cell_h;
        let baseline = renderer.baseline(area.y, row);
        let mut col = 0;
        while col < cols.min(cells.len()) {
            let cell = cells[col];
            let (_, bg) = resolve(palette, &cell, view, line_index, col);
            // 合并同色背景：一行里连续同色的格子只填一次
            let run_start = col;
            let mut run_end = col + 1;
            while run_end < cols.min(cells.len()) {
                let next = cells[run_end];
                let (_, next_bg) =
                    resolve(palette, &next, view, line_index, run_end);
                if next_bg != bg {
                    break;
                }
                run_end += 1;
            }
            if bg != palette.background {
                let rect = Rect::new(
                    area.x + run_start as f32 * renderer.cell_w,
                    y,
                    (run_end - run_start) as f32 * renderer.cell_w,
                    renderer.cell_h,
                );
                canvas.fill_rect(rect, bg);
            }
            for (index, cell) in
                cells.iter().enumerate().take(run_end).skip(run_start)
            {
                let (fg, _) = resolve(palette, cell, view, line_index, index);
                draw_glyph(
                    canvas,
                    text,
                    cell,
                    fg,
                    area.x + index as f32 * renderer.cell_w,
                    baseline,
                    renderer,
                );
            }
            col = run_end;
        }
    }

    if cursor {
        draw_cursor(
            canvas, text, grid, palette, renderer, view, area, cols, rows,
            scroll,
        );
    }
    draw_scrollbar(canvas, grid, palette, area, scroll);
    area
}

/// 解析一个格子的前景 / 背景，处理反显、选中与隐藏。
fn resolve(
    palette: &Palette,
    cell: &Cell,
    view: &View,
    line: usize,
    col: usize,
) -> (Color, Color) {
    let mut fg = palette.resolve(cell.attr.fg, palette.foreground);
    let mut bg = palette.resolve(cell.attr.bg, palette.background);

    if cell.attr.has(flags::REVERSE) {
        std::mem::swap(&mut fg, &mut bg);
    }
    if let Some(selection) = view.selection {
        if !selection.is_empty() && selection.contains(line, col) {
            fg = palette.selection_fg;
            bg = palette.selection_bg;
        }
    }
    if cell.attr.has(flags::HIDDEN) {
        fg = bg;
    }
    if cell.attr.has(flags::DIM) {
        fg = fg.with_alpha((fg.a as f64 / 255.0) * 0.6);
    }
    (fg, bg)
}

fn draw_glyph(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    cell: &Cell,
    fg: Color,
    x: f32,
    baseline: f32,
    renderer: &Renderer,
) {
    if cell.ch == ' ' || cell.ch == crate::grid::PLACEHOLDER {
        return;
    }
    let mut buf = [0u8; 4];
    let glyph = cell.ch.encode_utf8(&mut buf);
    text.draw_mono(canvas, glyph, x, baseline, renderer.font_size, fg, true);
    if cell.attr.has(flags::UNDERLINE) {
        let y = baseline + renderer.descent * 0.4;
        canvas.hline(x, y, renderer.cell_w, 1.0, fg);
    }
    if cell.attr.has(flags::STRIKE) {
        let y = baseline - renderer.ascent * 0.32;
        canvas.hline(x, y, renderer.cell_w, 1.0, fg);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_cursor(
    canvas: &mut Canvas,
    text: &mut TextEngine,
    grid: &Grid,
    palette: &Palette,
    renderer: &Renderer,
    view: &View,
    area: Rect,
    cols: usize,
    rows: usize,
    scroll: usize,
) {
    if !grid.cursor_visible() {
        return;
    }
    let cursor = grid.cursor();
    if cursor.col >= cols {
        return;
    }
    // 光标绝对行 = 历史长度 + 屏幕行；减去视图起点得到视图行
    let absolute = grid.scrollback_len() + cursor.row;
    let start = grid.absolute_len().saturating_sub(grid.rows() + scroll);
    let row = match absolute.checked_sub(start) {
        Some(row) if row < rows => row,
        _ => return,
    };
    let x = area.x + cursor.col as f32 * renderer.cell_w;
    let y = area.y + row as f32 * renderer.cell_h;
    if view.block_cursor {
        let rect = Rect::new(x, y, renderer.cell_w, renderer.cell_h);
        canvas.fill_rect(rect, palette.cursor);
        let cell = grid.cell(cursor.row, cursor.col);
        let mut buf = [0u8; 4];
        if cell.ch != ' ' {
            let glyph = cell.ch.encode_utf8(&mut buf);
            let baseline = renderer.baseline(area.y, row);
            text.draw_mono(
                canvas,
                glyph,
                x,
                baseline,
                renderer.font_size,
                palette.cursor_text,
                true,
            );
        }
    } else {
        let rect = Rect::new(x, y, 2.0, renderer.cell_h);
        canvas.fill_rect(rect, palette.cursor);
    }
}

fn draw_scrollbar(
    canvas: &mut Canvas,
    grid: &Grid,
    palette: &Palette,
    area: Rect,
    scroll: usize,
) {
    let total = grid.absolute_len();
    if grid.scrollback_len() == 0 || total == 0 {
        return;
    }
    let track = Rect::new(area.right() - 3.0, area.y, 3.0, area.h);
    let visible = grid.rows().min(total) as f32 / total as f32;
    let thumb_h = (area.h * visible).max(18.0).min(area.h);
    let progress = if total <= grid.rows() {
        0.0
    } else {
        let max_scroll = grid.scrollback_len();

        max_scroll.saturating_sub(scroll) as f32 / max_scroll as f32
    };
    let y = area.y + (area.h - thumb_h) * progress;
    let thumb = Rect::new(track.x, y, track.w, thumb_h);
    let color = palette.foreground.with_alpha(0.28);
    canvas.fill_rounded_rect(thumb, radius_all(1.5), color);
}

/// 像素坐标转绝对格子坐标，用于选区与鼠标上报。
pub fn point_at(
    grid: &Grid,
    renderer: &Renderer,
    area: Rect,
    scroll: usize,
    x: f32,
    y: f32,
) -> Option<Point> {
    if area.w <= 0.0 || area.h <= 0.0 {
        return None;
    }
    let col = ((x - area.x) / renderer.cell_w).floor();
    let row = ((y - area.y) / renderer.cell_h).floor();
    let col = col.clamp(0.0, (grid.cols() - 1) as f32) as usize;
    let row = row.clamp(0.0, (grid.rows() - 1) as f32) as usize;
    let line = grid.display_index(row, scroll.min(grid.scrollback_len()))?;
    Some(Point::new(line, col))
}

/// 由派生配置里的字体与字号构造渲染器。
pub fn renderer_for(text: &mut TextEngine, font_size: u32) -> Renderer {
    Renderer::new(text, font_size)
}

/// 便捷：把 `#rrggbb` 转成画布颜色，供上层拼提示条用。
pub fn color_of(rgb: Rgb) -> Color {
    Color::from_rgb(rgb)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Grid;

    fn text_colors() -> TermColors {
        TermColors {
            background: "#101010".into(),
            foreground: "#e0e0e0".into(),
            cursor: "#80c0ff".into(),
            cursor_text: "#101010".into(),
            selection_background: "#304060".into(),
            selection_foreground: "#ffffff".into(),
            ansi: (0..16).map(|i| format!("#{:02x}0000", i * 8)).collect(),
        }
    }

    fn renderer() -> Renderer {
        Renderer {
            cell_w: 8.0,
            cell_h: 16.0,
            font_size: 12.0,
            ascent: 10.0,
            descent: 3.0,
        }
    }

    #[test]
    fn indexed_palette_matches_xterm_cube() {
        let palette = Palette::from(&text_colors(), 1.0);
        assert_eq!(palette.indexed(196), Color::rgb(255, 0, 0));
        assert_eq!(palette.indexed(46), Color::rgb(0, 255, 0));
        assert_eq!(palette.indexed(21), Color::rgb(0, 0, 255));
        assert_eq!(palette.indexed(232), Color::rgb(8, 8, 8));
        assert_eq!(palette.indexed(255), Color::rgb(238, 238, 238));
    }

    #[test]
    fn background_is_filled_with_opacity() {
        let palette = Palette::from(&text_colors(), 0.5);
        let mut canvas = Canvas::new(40, 40);
        let mut text = TextEngine::new("missing", "missing");
        let grid = Grid::new(4, 2, 10);
        let view = View {
            block_cursor: false,
            ..View::default()
        };
        draw(
            &mut canvas,
            &mut text,
            &grid,
            &palette,
            &renderer(),
            &view,
            Rect::new(4.0, 4.0, 32.0, 32.0),
        );
        let pixel = canvas.pixel(0, 0);
        assert_eq!(pixel[3], 128);
    }

    #[test]
    fn selection_background_is_painted() {
        let palette = Palette::from(&text_colors(), 1.0);
        let mut canvas = Canvas::new(40, 40);
        let mut text = TextEngine::new("missing", "missing");
        let mut grid = Grid::new(4, 2, 10);
        grid.put_char('a');
        let view = View {
            selection: Some(Selection::new(Point::new(0, 0), Point::new(0, 1))),
            ..View::default()
        };
        draw(
            &mut canvas,
            &mut text,
            &grid,
            &palette,
            &renderer(),
            &view,
            Rect::new(4.0, 4.0, 32.0, 32.0),
        );
        // 取单元格上沿：选区背景铺满整格，而字形墨迹只落在基线附近，
        // 这样断言的是纯背景色而不是「背景 + 抗锯齿文字」的混合色。
        let pixel = canvas.pixel(6, 5);
        assert_eq!(&pixel[..3], &[0x30, 0x40, 0x60]);
    }

    #[test]
    fn point_at_maps_pixels_to_cells() {
        let grid = Grid::new(4, 2, 10);
        let area = Rect::new(4.0, 4.0, 32.0, 32.0);
        let point = point_at(&grid, &renderer(), area, 0, 20.0, 20.0).unwrap();
        assert_eq!(point.col, 2);
        assert_eq!(point.line, 1);
    }

    #[test]
    fn point_at_clamps_out_of_bounds() {
        let grid = Grid::new(4, 2, 10);
        let area = Rect::new(4.0, 4.0, 32.0, 32.0);
        let point =
            point_at(&grid, &renderer(), area, 0, 200.0, 200.0).unwrap();
        assert_eq!(point.col, 3);
        assert_eq!(point.line, 1);
    }

    #[test]
    fn reverse_swaps_colors() {
        let palette = Palette::from(&text_colors(), 1.0);
        let mut cell = Cell::new('x', crate::grid::Attr::DEFAULT);
        cell.attr.set(flags::REVERSE, true);
        let view = View::default();
        let (fg, bg) = resolve(&palette, &cell, &view, 0, 0);
        assert_eq!(fg, palette.background);
        assert_eq!(bg, palette.foreground);
    }
}
