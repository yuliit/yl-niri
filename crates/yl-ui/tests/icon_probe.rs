//! 内置图标的肉眼检查工具：把 16×16 的覆盖度打成 ASCII 图。
//!
//! 图标是代码画的，形状对不对没法用断言表达，所以这里只负责「画出来给人看」。
//! 运行时加 `--nocapture` 才看得到输出：`cargo test -p yl-ui --test icon_probe
//! -- --nocapture`。字符按覆盖率分档：`.` 全透、`-` 淡、`+` 中、`#` 实。

use yl_ui::geom::Rect;
use yl_ui::{icon, Canvas, Color};

fn dump(name: &str, draw: impl Fn(&mut Canvas, Rect, Color)) {
    let mut canvas = Canvas::new(16, 16);
    draw(&mut canvas, Rect::new(0.0, 0.0, 16.0, 16.0), Color::WHITE);
    println!("=== {name} ===");
    for y in 0..16 {
        let mut line = String::new();
        for x in 0..16 {
            let a = canvas.pixel(x, y)[3];
            line.push(match a {
                0 => '.',
                1..=90 => '-',
                91..=180 => '+',
                _ => '#',
            });
        }
        println!("{line}");
    }
}

#[test]
fn dump_icons() {
    dump("bluetooth", icon::bluetooth);
    dump("panel_tiles", icon::panel_tiles);
    dump("quick_toggle", icon::quick_toggle);
    dump("tray_chip", icon::tray_chip);
    dump("settings", icon::settings);
    dump("grid", |c, r, col| {
        icon::chevron_dir(c, r, (0.0, -1.0), col)
    });
    dump("tray_chevron", |c, r, col| {
        icon::chevron_flat(c, r, (0.0, -1.0), col)
    });
}
