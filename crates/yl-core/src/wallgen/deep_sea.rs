//! 深海：水面斜插的光柱、横游的鲨鱼与穿过光柱的鱼群。

use crate::png::Image;

use super::primitives::{blend, capsule, cover, ellipse, put, ramp, rand, RgbF};

/// 三角形的精确符号距离：内部为负，边缘为 0。
///
/// 鳍片是带方向的一片三角，`cone` 只能画水平底边的，所以单独算三条边。
/// 内外判定要三条边同时成立：只取最近一条边时，远处像素到两条边几乎等距，
/// 浮点误差会让符号来回翻转，整片区域会被误判成内部。
#[allow(clippy::too_many_arguments)]
pub(super) fn triangle(
    px: f32,
    py: f32,
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
    cx: f32,
    cy: f32,
) -> f32 {
    let e0 = (bx - ax, by - ay);
    let e1 = (cx - bx, cy - by);
    let e2 = (ax - cx, ay - cy);
    let v0 = (px - ax, py - ay);
    let v1 = (px - bx, py - by);
    let v2 = (px - cx, py - cy);
    let project = |v: (f32, f32), e: (f32, f32)| {
        let t = ((v.0 * e.0 + v.1 * e.1) / (e.0 * e.0 + e.1 * e.1).max(1e-6))
            .clamp(0.0, 1.0);
        let q = (v.0 - e.0 * t, v.1 - e.1 * t);
        (q.0 * q.0 + q.1 * q.1).sqrt()
    };
    let dist = project(v0, e0).min(project(v1, e1)).min(project(v2, e2));
    let s = if e0.0 * e2.1 - e0.1 * e2.0 >= 0.0 {
        1.0
    } else {
        -1.0
    };
    let c0 = s * (v0.0 * e0.1 - v0.1 * e0.0);
    let c1 = s * (v1.0 * e1.1 - v1.1 * e1.0);
    let c2 = s * (v2.0 * e2.1 - v2.1 * e2.0);
    if c0 >= 0.0 && c1 >= 0.0 && c2 >= 0.0 {
        -dist
    } else {
        dist
    }
}
/// 深海：光柱从水面斜插下来，鲨鱼横着游过，鱼群穿过光柱，
/// 水底压着一层层岩层，礁石与假山之间蹲着带钓竿的灯笼鱼。
///
/// 没有天空、山脊、房屋与直线：整张图只靠竖直方向的光比和几层剪影给出体积。
/// 水面最亮，往下迅速沉到近黑；礁石与鱼的色相跟着主题走，亮度压得很低。
pub(super) fn deep_sea(image: &mut Image, hue: f64, seed: u64) {
    let width = image.width;
    let height = image.height;
    let wf = width as f32;
    let hf = height as f32;
    let min_side = wf.min(hf);
    let tau = std::f32::consts::TAU;

    // 水色：水面偏亮，往下迅速压到近黑。
    let surface = RgbF::hsl(hue + 4.0, 0.54, 0.300);
    let mid = RgbF::hsl(hue + 14.0, 0.56, 0.098);
    let abyss = RgbF::hsl(hue + 24.0, 0.58, 0.030);
    let shaft_color = RgbF::hsl(hue - 22.0, 0.26, 0.82);

    // 四道斜光柱，越往下越宽、越淡。
    let mut shafts = Vec::with_capacity(4);
    for k in 0..4u64 {
        shafts.push((
            0.06 + rand(seed, 10 + k) * 0.88,
            (rand(seed, 20 + k) - 0.5) * 0.18,
            (0.016 + rand(seed, 30 + k) * 0.050) * wf,
            0.26 + rand(seed, 40 + k) * 0.34,
        ));
    }

    // 鲨鱼：吻端收尖、尾柄收细，背鳍、胸鳍、尾鳍各成一片。
    let shark_cx = (0.42 + (rand(seed, 50) - 0.5) * 0.10) * wf;
    let shark_cy = (0.30 + (rand(seed, 51) - 0.5) * 0.07) * hf;
    let shark_rx = 0.255 * wf;
    let shark_ry = 0.072 * min_side;
    let shark_ang = -0.06 + (rand(seed, 52) - 0.5) * 0.10;
    let (ca, sa) = (shark_ang.cos(), shark_ang.sin());
    let body_color = RgbF::hsl(hue + 18.0, 0.52, 0.068);
    let belly_color = RgbF::hsl(hue + 36.0, 0.24, 0.205);
    let gill_color = RgbF::hsl(hue + 8.0, 0.46, 0.012);
    let eye_pale = RgbF::hsl(hue - 18.0, 0.24, 0.56);
    let eye_dark = RgbF::hsl(hue + 6.0, 0.44, 0.010);
    let mouth_color = RgbF::hsl(hue + 44.0, 0.30, 0.014);
    let tooth_color = RgbF::hsl(hue - 16.0, 0.14, 0.72);

    // 鱼群：一队小鱼斜着穿过光柱，队形、朝向与大小都由 seed 派生。
    let school_cx = (0.26 + (rand(seed, 100) - 0.5) * 0.14) * wf;
    let school_cy = (0.19 + (rand(seed, 101) - 0.5) * 0.08) * hf;
    let school_dir = -0.52 + (rand(seed, 102) - 0.5) * 0.26;
    let mut school = Vec::with_capacity(18);
    for k in 0..18u64 {
        let along = (k as f32 / 17.0 - 0.5) * 0.34 * wf;
        let across = (rand(seed, 110 + k) - 0.5) * 0.13 * hf;
        let cx =
            school_cx + along * school_dir.cos() - across * school_dir.sin();
        let cy =
            school_cy + along * school_dir.sin() + across * school_dir.cos();
        school.push((
            cx,
            cy,
            min_side * (0.013 + rand(seed, 130 + k) * 0.009),
            -0.16 + (rand(seed, 150 + k) - 0.5) * 0.50,
        ));
    }
    let fish_color = RgbF::hsl(hue + 6.0, 0.32, 0.200);
    let fish_belly = RgbF::hsl(hue - 26.0, 0.20, 0.470);
    let fish_tail = RgbF::hsl(hue + 2.0, 0.30, 0.120);

    // 神仙鱼：竖扁的菱形身体，背鳍腹鳍上下拉长，身上三道深色竖纹。
    let mut angels = Vec::with_capacity(5);
    for k in 0..5u64 {
        angels.push((
            (0.66 + rand(seed, 600 + k) * 0.26) * wf,
            (0.30 + rand(seed, 610 + k) * 0.30) * hf,
            min_side * (0.046 + rand(seed, 620 + k) * 0.028),
            -0.10 + (rand(seed, 630 + k) - 0.5) * 0.24,
        ));
    }
    let angel_body = RgbF::hsl(hue - 6.0, 0.30, 0.300);
    let angel_stripe = RgbF::hsl(hue + 20.0, 0.48, 0.045);
    let angel_fin = RgbF::hsl(hue - 20.0, 0.26, 0.200);

    // 河豚：圆滚滚一只，全身短刺，两只大眼睛朝前。
    let puffer_cx = (0.16 + (rand(seed, 650) - 0.5) * 0.06) * wf;
    let puffer_cy = (0.50 + (rand(seed, 651) - 0.5) * 0.05) * hf;
    let puffer_s = min_side * 0.072;
    let puffer_color = RgbF::hsl(hue + 16.0, 0.38, 0.150);
    let puffer_belly = RgbF::hsl(hue - 8.0, 0.18, 0.420);

    // 鳐鱼：一片菱形贴着水床滑过，后面拖一条细长的尾巴。
    let ray_cx = (0.50 + (rand(seed, 640) - 0.5) * 0.06) * wf;
    let ray_cy = (0.745 + (rand(seed, 641) - 0.5) * 0.03) * hf;
    let ray_s = min_side * 0.098;
    let ray_ang = 0.04 + (rand(seed, 642) - 0.5) * 0.06;
    let (rca, rsa) = (ray_ang.cos(), ray_ang.sin());
    let ray_color = RgbF::hsl(hue + 10.0, 0.34, 0.085);
    let ray_belly = RgbF::hsl(hue + 30.0, 0.20, 0.240);

    // 海鳗：贴着礁石脚边滑过，身子一节节扭着，头探在最前面。
    let moray_y = 0.838 * hf;
    let moray_amp = 0.030 * hf;
    let moray_phase = rand(seed, 660) * tau;
    let moray_segs = 12u32;
    let moray_r = min_side * 0.030;
    let mut moray = Vec::with_capacity(moray_segs as usize + 1);
    for k in 0..=moray_segs {
        let t = k as f32 / moray_segs as f32;
        let x = (0.38 + t * 0.215) * wf;
        let y = moray_y
            + (t * 4.2 * tau + moray_phase).sin() * moray_amp * (0.4 + t * 0.7);
        moray.push((x, y));
    }
    let moray_color = RgbF::hsl(hue + 30.0, 0.40, 0.070);

    // 灯笼鱼：蹲在礁石缝里，头顶一根钓竿，竿梢一颗发光的小球。
    let mut lurkers = Vec::with_capacity(3);
    for (k, anchor) in [0.21f32, 0.52, 0.87].into_iter().enumerate() {
        let slot = k as u64;
        lurkers.push((
            (anchor + (rand(seed, 160 + slot) - 0.5) * 0.035) * wf,
            (0.735 + (rand(seed, 170 + slot) - 0.5) * 0.045) * hf,
            min_side * (0.040 + rand(seed, 180 + slot) * 0.014),
        ));
    }
    let lurker_color = RgbF::hsl(hue + 22.0, 0.44, 0.024);
    let lure_color = RgbF::hsl(hue - 34.0, 0.42, 0.78);

    // 三只水母：右中、左下、中下各一只，位置由 seed 派生。
    let jellies = [
        (
            (0.70 + rand(seed, 60) * 0.14) * wf,
            (0.52 + rand(seed, 61) * 0.08) * hf,
            min_side * (0.050 + rand(seed, 62) * 0.020),
        ),
        (
            (0.18 + rand(seed, 63) * 0.10) * wf,
            (0.60 + rand(seed, 64) * 0.08) * hf,
            min_side * (0.034 + rand(seed, 65) * 0.014),
        ),
        (
            (0.40 + rand(seed, 66) * 0.10) * wf,
            (0.50 + rand(seed, 67) * 0.06) * hf,
            min_side * (0.026 + rand(seed, 68) * 0.012),
        ),
    ];
    let bell_top = RgbF::hsl(hue - 28.0, 0.38, 0.375);
    let bell_deep = RgbF::hsl(hue - 16.0, 0.48, 0.105);
    let tentacle_color = RgbF::hsl(hue - 24.0, 0.34, 0.60);
    let glow_color = RgbF::hsl(hue - 32.0, 0.40, 0.76);

    // 礁石：远排淡、近排黑。按列各存一条轮廓线，逐像素只查表。
    let mut far_top = vec![hf * 1.3; width as usize];
    let mut far_id = vec![0u8; width as usize];
    let mut near_top = vec![hf * 1.3; width as usize];
    let mut near_id = vec![0u8; width as usize];

    #[allow(clippy::too_many_arguments)]
    fn mound(
        top: &mut [f32],
        tag: &mut [u8],
        cx: f32,
        half: f32,
        base: f32,
        peak: f32,
        phase: f32,
        id: u8,
    ) {
        let half = half.max(2.0);
        let last = top.len() as f32 - 1.0;
        let x0 = (cx - half).max(0.0) as usize;
        let x1 = (cx + half).min(last) as usize;
        for xi in x0..=x1 {
            let t = (xi as f32 - cx) / half;
            if !(-1.0..=1.0).contains(&t) {
                continue;
            }
            // 钟形轮廓叠三层噪声：像被水冲过的石头，而不是土包。
            let shape = (1.0 - t * t).max(0.0).powf(0.34);
            let jag = 1.0
                + 0.15 * (t * 6.0 + phase).sin()
                + 0.08 * (t * 13.0 + phase * 1.9).sin()
                + 0.05 * (t * 23.0 + phase * 2.7).sin();
            let y = base - peak * shape * jag;
            if y < top[xi] {
                top[xi] = y;
                tag[xi] = id;
            }
        }
    }

    let far_rock = [
        RgbF::hsl(hue + 12.0, 0.28, 0.125),
        RgbF::hsl(hue + 6.0, 0.30, 0.100),
        RgbF::hsl(hue + 18.0, 0.26, 0.115),
        RgbF::hsl(hue + 2.0, 0.32, 0.088),
    ];
    let near_rock = [
        RgbF::hsl(hue + 14.0, 0.36, 0.062),
        RgbF::hsl(hue + 24.0, 0.34, 0.042),
        RgbF::hsl(hue + 4.0, 0.38, 0.055),
    ];

    // 远排：贴着水床的一串矮丘，连起来就是一道远岸。
    for k in 0..5u64 {
        let cx =
            (0.06 + k as f32 * 0.22 + (rand(seed, 300 + k) - 0.5) * 0.09) * wf;
        mound(
            &mut far_top,
            &mut far_id,
            cx,
            wf * (0.11 + rand(seed, 310 + k) * 0.07),
            hf * 0.955,
            hf * (0.05 + rand(seed, 320 + k) * 0.045),
            rand(seed, 330 + k) * tau,
            k as u8,
        );
    }

    // 近排：四座高一点的礁石，第二座开一个天然石孔。
    let near_anchor = [0.09f32, 0.33, 0.61, 0.88];
    let mut near_cx = [0.0f32; 4];
    for k in 0..4u64 {
        let cx =
            (near_anchor[k as usize] + (rand(seed, 340 + k) - 0.5) * 0.03) * wf;
        near_cx[k as usize] = cx;
        mound(
            &mut near_top,
            &mut near_id,
            cx,
            wf * (0.062 + rand(seed, 350 + k) * 0.030),
            hf * 1.02,
            hf * (0.22 + rand(seed, 360 + k) * 0.09),
            rand(seed, 370 + k) * tau,
            k as u8,
        );
    }
    let hole_x = near_cx[1];
    let hole_y = hf * 0.845;
    let hole_rx = (wf * 0.028).max(2.0);
    let hole_ry = (hf * 0.052).max(2.0);

    // 假山：近礁脚边堆着的一圈圆石，大小、位置都由 seed 派生。
    let mut boulders = Vec::with_capacity(9);
    for (ci, anchor) in [0.14f32, 0.47, 0.80].into_iter().enumerate() {
        let k = ci as u64;
        let bx = (anchor + (rand(seed, 700 + k) - 0.5) * 0.06) * wf;
        let by = (0.946 + rand(seed, 710 + k) * 0.036) * hf;
        let br = min_side * (0.054 + rand(seed, 720 + k) * 0.030);
        boulders.push((bx, by, br));
        boulders.push((bx - br * 0.92, by + br * 0.26, br * 0.62));
        boulders.push((bx + br * 0.34, by - br * 0.70, br * 0.48));
    }
    let boulder_color = RgbF::hsl(hue + 20.0, 0.30, 0.085);

    // 水床：一层层压着的水底岩层，越往下越暗。
    let floor_phase = rand(seed, 70) * tau;
    let band_h = (hf * 0.024).max(2.0);
    let mut strata = [abyss; 6];
    for (k, slot) in strata.iter_mut().enumerate() {
        let j = k as u64;
        *slot = RgbF::hsl(
            hue + 16.0 + rand(seed, 400 + j) as f64 * 10.0,
            0.42,
            0.048 + rand(seed, 410 + j) as f64 * 0.036,
        );
    }

    for y in 0..height {
        let ny = y as f32 / hf;
        let py = y as f32;
        for x in 0..width {
            let nx = x as f32 / wf;
            let px = x as f32;
            let col = x as usize;
            let mut color =
                ramp(&[(0.0, surface), (0.42, mid), (1.0, abyss)], ny);

            // 水顶：贴近水面的一线亮，从水下看水面就是一整片银光。
            color = color.over(shaft_color, (1.0 - ny / 0.035).max(0.0) * 0.28);
            // 水面涟漪：两重频率错开的波，碎成一格一格的光斑。
            if ny < 0.20 {
                let rip = ((nx * 9.0 * tau + ny * 3.0).sin() * 0.5 + 0.5)
                    * ((nx * 15.0 * tau - ny * 5.0).sin() * 0.5 + 0.5);
                let fade = (1.0 - ny / 0.20).powf(2.0);
                color = color.over(shaft_color, rip * fade * 0.22);
            }

            // 光柱：中心随深度缓慢漂移，越深越宽越淡；
            // 再叠一层竖向的明暗，光柱才像穿过起伏的水面，而不是一根塑料管。
            let shimmer =
                0.84 + 0.16 * (ny * 24.0 + nx * 3.0).sin().abs();
            let mut beam = 0.0f32;
            for (cx0, drift, half_w, strength) in &shafts {
                let cx = *cx0 + *drift * ny;
                let dx = (nx - cx) * wf;
                let w = half_w * (1.0 + ny * 0.9);
                let fall = (-(dx * dx) / (w * w)).exp();
                beam += fall * strength * (1.0 - ny).powf(1.4) * shimmer;
            }
            color = color.over(shaft_color, beam * 0.13);

            // 远礁：淡一档，只当背景里的块面。
            let ft = far_top[col];
            if py > ft {
                let id = far_id[col] as usize % far_rock.len();
                let deep = ((py - ft) / (hf * 0.16)).clamp(0.0, 1.0);
                color = color.mix(
                    far_rock[id].mix(abyss, deep * 0.60),
                    (py - ft).clamp(0.0, 1.0),
                );
                let rim = (1.0 - (py - ft) / (min_side * 0.004)).max(0.0);
                color = color.over(shaft_color, rim * rim * 0.12);
            }

            // 水床：按深度切层，每层一档色，层缝处压一道暗线。
            let floor_y = hf * 0.900
                + (nx * 2.0 * tau + floor_phase).sin() * hf * 0.016
                + (nx * 5.0 * tau + floor_phase * 1.7).sin() * hf * 0.007;
            let fd = py - floor_y;
            if fd > 0.0 {
                let band = ((fd / band_h) as usize) % strata.len();
                let seam = fd - band as f32 * band_h;
                let deep = (fd / (hf * 0.10)).clamp(0.0, 1.0);
                let rock = strata[band]
                    .mix(abyss, deep * 0.55)
                    .mix(abyss, (1.0 - seam / 1.6).max(0.0) * 0.45);
                color = color.mix(rock, fd.clamp(0.0, 1.0));
                let rim = (1.0 - fd / 3.0).max(0.0);
                color = color.over(shaft_color, rim * rim * 0.22);
            }

            // 鲨鱼身后一团散射光：水面漏下来的光被它挡住，剪影才有体积。
            let gx = (px - shark_cx) / (shark_rx * 1.85);
            let gy = (py - shark_cy) / (shark_ry * 6.2);
            let gr = (gx * gx + gy * gy).sqrt();
            let bk = (1.0 - gr).max(0.0);
            color = color.over(shaft_color, bk * bk * 0.24);

            // 鲨鱼：转到身体坐标系再算形状，整体带一点俯角。
            let lx = (px - shark_cx) * ca + (py - shark_cy) * sa;
            let ly = -(px - shark_cx) * sa + (py - shark_cy) * ca;
            if lx.abs() < shark_rx * 1.72 && ly.abs() < shark_ry * 2.40 {
                // 身子：三段椭圆叠成纺锤形，吻端圆钝，尾柄收细。
                let mut wd =
                    ellipse(lx, ly, 0.0, 0.0, shark_rx * 0.70, shark_ry);
                wd = wd.min(ellipse(
                    lx,
                    ly,
                    shark_rx * 0.52,
                    shark_ry * 0.02,
                    shark_rx * 0.46,
                    shark_ry * 0.86,
                ));
                wd = wd.min(ellipse(
                    lx,
                    ly,
                    -shark_rx * 0.74,
                    shark_ry * 0.08,
                    shark_rx * 0.36,
                    shark_ry * 0.58,
                ));
                wd = wd.min(ellipse(
                    lx,
                    ly,
                    -shark_rx * 1.02,
                    shark_ry * 0.12,
                    shark_rx * 0.18,
                    shark_ry * 0.30,
                ));
                // 背鳍：一片向后倒的三角。
                wd = wd.min(triangle(
                    lx,
                    ly,
                    -shark_rx * 0.24,
                    -shark_ry * 0.62,
                    shark_rx * 0.22,
                    -shark_ry * 0.78,
                    -shark_rx * 0.58,
                    -shark_ry * 2.05,
                ));
                // 胸鳍：身子下侧斜出的一片，尖朝后。
                wd = wd.min(triangle(
                    lx,
                    ly,
                    shark_rx * 0.30,
                    shark_ry * 0.48,
                    -shark_rx * 0.12,
                    shark_ry * 0.58,
                    -shark_rx * 0.42,
                    shark_ry * 1.45,
                ));
                // 尾鳍：尾根甩出去的两片，上片大、下片小。
                wd = wd.min(triangle(
                    lx,
                    ly,
                    -shark_rx * 0.96,
                    -shark_ry * 0.06,
                    -shark_rx * 1.10,
                    0.0,
                    -shark_rx * 1.60,
                    -shark_ry * 1.25,
                ));
                wd = wd.min(triangle(
                    lx,
                    ly,
                    -shark_rx * 0.96,
                    shark_ry * 0.06,
                    -shark_rx * 1.10,
                    0.0,
                    -shark_rx * 1.55,
                    shark_ry * 1.15,
                ));
                let wc = cover(wd);
                if wc > 0.0 {
                    let belly = (ly / shark_ry).clamp(0.0, 1.0);
                    color = color
                        .mix(body_color.mix(belly_color, belly * 0.74), wc);
                    // 背脊一道很淡的轮廓光，来自水面。
                    let band =
                        (1.0 - (wd.abs() / (min_side * 0.0035))).max(0.0);
                    let top = ((-ly) / shark_ry).clamp(0.0, 1.0);
                    color = color.over(shaft_color, band * band * top * 0.30);
                    // 鳃裂：三道向后弯的短竖线。
                    for k in 0..3u32 {
                        let gx = shark_rx * (0.26 + k as f32 * 0.050);
                        let g = capsule(
                            lx,
                            ly,
                            gx,
                            -shark_ry * 0.34,
                            gx + shark_ry * 0.05,
                            shark_ry * 0.34,
                            shark_ry * 0.035,
                        );
                        color = color.mix(gill_color, cover(g) * wc);
                    }
                    // 眼睛：淡色眼球 + 深瞳 + 一点高光。
                    let sclera = ellipse(
                        lx,
                        ly,
                        shark_rx * 0.60,
                        -shark_ry * 0.26,
                        shark_ry * 0.19,
                        shark_ry * 0.19,
                    );
                    color = color.mix(eye_pale, cover(sclera) * wc);
                    let pupil = ellipse(
                        lx,
                        ly,
                        shark_rx * 0.62,
                        -shark_ry * 0.26,
                        shark_ry * 0.095,
                        shark_ry * 0.095,
                    );
                    color = color.mix(eye_dark, cover(pupil) * wc);
                    let glint = ellipse(
                        lx,
                        ly,
                        shark_rx * 0.59,
                        -shark_ry * 0.33,
                        shark_ry * 0.045,
                        shark_ry * 0.045,
                    );
                    color = color.mix(
                        RgbF::hsl(hue + 40.0, 0.10, 0.72),
                        cover(glint) * wc,
                    );
                    // 嘴：吻下一道弧形裂口，上唇挂一排三角牙。
                    let mut md = capsule(
                        lx,
                        ly,
                        shark_rx * 0.58,
                        shark_ry * 0.34,
                        shark_rx * 0.82,
                        shark_ry * 0.30,
                        shark_ry * 0.050,
                    );
                    md = md.min(capsule(
                        lx,
                        ly,
                        shark_rx * 0.82,
                        shark_ry * 0.30,
                        shark_rx * 0.96,
                        shark_ry * 0.06,
                        shark_ry * 0.040,
                    ));
                    color = color.mix(mouth_color, cover(md) * wc);
                    for k in 0..5u32 {
                        let t = 0.62 + k as f32 * 0.064;
                        let mx = shark_rx * t;
                        let my = shark_ry * (0.32 - 0.05 * k as f32);
                        let tooth = triangle(
                            lx,
                            ly,
                            mx - shark_ry * 0.05,
                            my,
                            mx + shark_ry * 0.05,
                            my,
                            mx,
                            my - shark_ry * 0.16,
                        );
                        color =
                            color.mix(tooth_color, cover(tooth) * wc * 0.58);
                    }
                }
            }

            // 鱼群：小鱼的身子是一条斜椭圆，尾巴两片小三角。
            for (fx, fy, flen, fang) in &school {
                let dx = px - *fx;
                let dy = py - *fy;
                if dx.abs() > flen * 1.5 || dy.abs() > flen * 0.9 {
                    continue;
                }
                let (fc, fs) = (fang.cos(), fang.sin());
                let ux = dx * fc + dy * fs;
                let uy = -dx * fs + dy * fc;
                let mut fd =
                    ellipse(ux, uy, 0.0, 0.0, flen * 0.52, flen * 0.21);
                for dir in [-1.0f32, 1.0] {
                    fd = fd.min(capsule(
                        ux,
                        uy,
                        -flen * 0.42,
                        0.0,
                        -flen * 0.92,
                        dir * flen * 0.30,
                        flen * 0.10,
                    ));
                }
                let a = cover(fd);
                if a > 0.0 {
                    let shade =
                        ((uy / (flen * 0.21) + 1.0) * 0.5).clamp(0.0, 1.0);
                    let body = fish_color.mix(fish_belly, shade * shade * 0.55);
                    let tail = cover(capsule(
                        ux,
                        uy,
                        -flen * 0.42,
                        0.0,
                        -flen * 0.92,
                        0.0,
                        flen * 0.09,
                    ));
                    color = color.mix(body, a);
                    color = color.mix(fish_tail, tail * 0.55);
                    let eye = ellipse(
                        ux,
                        uy,
                        flen * 0.34,
                        -flen * 0.05,
                        flen * 0.075,
                        flen * 0.075,
                    );
                    color = color.mix(eye_dark, cover(eye) * a);
                }
            }

            // 神仙鱼：竖扁的身子，上下拉长的鳍，身上三道深色竖纹。
            for (fx, fy, fs, fang) in &angels {
                let dx = px - *fx;
                let dy = py - *fy;
                if dx.abs() > fs * 1.8 || dy.abs() > fs * 2.2 {
                    continue;
                }
                let (fc, fsn) = (fang.cos(), fang.sin());
                let ux = dx * fc + dy * fsn;
                let uy = -dx * fsn + dy * fc;
                let mut ad = ellipse(ux, uy, 0.0, 0.0, fs * 0.44, fs * 0.78);
                let mut fd = triangle(
                    ux,
                    uy,
                    -fs * 0.10,
                    -fs * 0.60,
                    fs * 0.24,
                    -fs * 0.66,
                    -fs * 0.36,
                    -fs * 1.85,
                );
                fd = fd.min(triangle(
                    ux,
                    uy,
                    -fs * 0.10,
                    fs * 0.60,
                    fs * 0.24,
                    fs * 0.66,
                    -fs * 0.36,
                    fs * 1.75,
                ));
                fd = fd.min(triangle(
                    ux,
                    uy,
                    -fs * 0.32,
                    -fs * 0.26,
                    -fs * 0.32,
                    fs * 0.26,
                    -fs * 1.15,
                    0.0,
                ));
                ad = ad.min(fd);
                let a = cover(ad);
                if a > 0.0 {
                    color = color.mix(angel_fin, cover(fd) * 0.85);
                    color = color.mix(angel_body, a);
                    for k in 0..3u32 {
                        let sx = (-0.16 + k as f32 * 0.20) * fs;
                        let st = capsule(
                            ux,
                            uy,
                            sx,
                            -fs * 0.46,
                            sx + fs * 0.04,
                            fs * 0.46,
                            fs * 0.052,
                        );
                        color = color.mix(angel_stripe, cover(st) * a * 0.85);
                    }
                    let eye = ellipse(
                        ux,
                        uy,
                        fs * 0.26,
                        -fs * 0.08,
                        fs * 0.085,
                        fs * 0.085,
                    );
                    color = color.mix(eye_dark, cover(eye) * a);
                }
            }

            // 河豚：一只圆球，周身短刺，两只大眼睛。
            {
                let dx = px - puffer_cx;
                let dy = py - puffer_cy;
                if dx.abs() < puffer_s * 1.4 && dy.abs() < puffer_s * 1.4 {
                    let mut pd =
                        ellipse(dx, dy, 0.0, 0.0, puffer_s, puffer_s * 0.92);
                    for k in 0..14u32 {
                        let ang = k as f32 / 14.0 * tau + 0.2;
                        let (sc, ss) = (ang.cos(), ang.sin());
                        pd = pd.min(capsule(
                            dx,
                            dy,
                            sc * puffer_s * 0.84,
                            ss * puffer_s * 0.78,
                            sc * puffer_s * 1.14,
                            ss * puffer_s * 1.06,
                            puffer_s * 0.055,
                        ));
                    }
                    let a = cover(pd);
                    if a > 0.0 {
                        let belly = (dy / puffer_s).clamp(0.0, 1.0);
                        color = color.mix(
                            puffer_color
                                .mix(puffer_belly, belly * belly * 0.55),
                            a,
                        );
                        for dir in [-1.0f32, 1.0] {
                            let sc = ellipse(
                                dx,
                                dy,
                                puffer_s * 0.36,
                                dir * puffer_s * 0.26,
                                puffer_s * 0.17,
                                puffer_s * 0.17,
                            );
                            color = color.mix(eye_pale, cover(sc) * a * 0.90);
                            let pu = ellipse(
                                dx,
                                dy,
                                puffer_s * 0.38,
                                dir * puffer_s * 0.26,
                                puffer_s * 0.075,
                                puffer_s * 0.075,
                            );
                            color = color.mix(eye_dark, cover(pu) * a);
                        }
                        let lip = capsule(
                            dx,
                            dy,
                            puffer_s * 0.50,
                            -puffer_s * 0.06,
                            puffer_s * 0.78,
                            0.0,
                            puffer_s * 0.05,
                        );
                        color = color.mix(mouth_color, cover(lip) * a);
                    }
                }
            }

            // 鳐鱼：一片菱形贴着水床滑过，后面拖一条细长尾巴。
            {
                let dx = px - ray_cx;
                let dy = py - ray_cy;
                if dx.abs() < ray_s * 2.2 && dy.abs() < ray_s * 1.2 {
                    let ux = dx * rca + dy * rsa;
                    let uy = -dx * rsa + dy * rca;
                    let mut rd = triangle(
                        ux,
                        uy,
                        ray_s * 1.05,
                        0.0,
                        -ray_s * 0.30,
                        -ray_s * 0.72,
                        -ray_s * 0.52,
                        0.0,
                    );
                    rd = rd.min(triangle(
                        ux,
                        uy,
                        ray_s * 1.05,
                        0.0,
                        -ray_s * 0.30,
                        ray_s * 0.72,
                        -ray_s * 0.52,
                        0.0,
                    ));
                    rd = rd.min(capsule(
                        ux,
                        uy,
                        -ray_s * 0.48,
                        0.0,
                        -ray_s * 1.85,
                        ray_s * 0.10,
                        ray_s * 0.045,
                    ));
                    let a = cover(rd);
                    if a > 0.0 {
                        let belly = (uy / (ray_s * 0.72)).clamp(0.0, 1.0);
                        color = color.mix(
                            ray_color.mix(ray_belly, belly * belly * 0.40),
                            a,
                        );
                        for dir in [-1.0f32, 1.0] {
                            let eye = ellipse(
                                ux,
                                uy,
                                ray_s * 0.78,
                                dir * ray_s * 0.16,
                                ray_s * 0.075,
                                ray_s * 0.075,
                            );
                            color = color.mix(eye_dark, cover(eye) * a);
                        }
                    }
                }
            }

            // 灯笼鱼：圆钝的身子、大眼、咧嘴，头顶斜挑一根钓竿。
            for (fx, fy, flen) in &lurkers {
                let flen = *flen;
                let dx = px - *fx;
                let dy = py - *fy;
                if dx.abs() > flen * 2.0 || dy.abs() > flen * 1.8 {
                    continue;
                }
                let mut bd = ellipse(dx, dy, 0.0, 0.0, flen, flen * 0.62);
                for dir in [-1.0f32, 1.0] {
                    bd = bd.min(capsule(
                        dx,
                        dy,
                        -flen * 0.82,
                        0.0,
                        -flen * 1.34,
                        dir * flen * 0.55,
                        flen * 0.12,
                    ));
                }
                let a = cover(bd);
                if a > 0.0 {
                    color = color.mix(lurker_color, a);
                    let sclera = ellipse(
                        dx,
                        dy,
                        flen * 0.30,
                        -flen * 0.12,
                        flen * 0.27,
                        flen * 0.27,
                    );
                    color = color.mix(eye_pale, cover(sclera) * a * 0.80);
                    let pupil = ellipse(
                        dx,
                        dy,
                        flen * 0.35,
                        -flen * 0.12,
                        flen * 0.13,
                        flen * 0.13,
                    );
                    color = color.mix(eye_dark, cover(pupil) * a);
                    let jaw = capsule(
                        dx,
                        dy,
                        flen * 0.22,
                        flen * 0.34,
                        flen * 0.70,
                        flen * 0.22,
                        flen * 0.045,
                    );
                    color = color.mix(mouth_color, cover(jaw) * a);
                }
                // 钓竿与竿梢的光球。
                let tip = (flen * 1.02, -flen * 1.34);
                let rod = capsule(
                    dx,
                    dy,
                    flen * 0.12,
                    -flen * 0.55,
                    tip.0,
                    tip.1,
                    flen * 0.035,
                );
                color = color.mix(lurker_color, cover(rod) * 0.90);
                let reach =
                    ((dx - tip.0).powi(2) + (dy - tip.1).powi(2)).sqrt();
                let glow = (1.0 - reach / (flen * 0.95)).max(0.0);
                color = color.over(lure_color, glow * glow * 0.30);
                let bulb =
                    ellipse(dx, dy, tip.0, tip.1, flen * 0.13, flen * 0.13);
                color = color.mix(lure_color, cover(bulb) * 0.95);
            }

            // 水母：先铺一圈光，再画触须，最后扣上伞盖。
            for (jx, jy, jr) in jellies {
                let jry = jr * 0.76;
                let gd = ((px - jx).powi(2) + (py - jy).powi(2)).sqrt();
                let glow = (1.0 - gd / (jr * 3.2)).max(0.0);
                color = color.over(glow_color, glow * glow * 0.13);

                if py > jy - jry
                    && py < jy + jry * 4.6
                    && (px - jx).abs() < jr * 1.7
                {
                    // 触须：六根向下飘的细带，越往下越淡越细。
                    let strands = 6u32;
                    for k in 0..strands {
                        let off =
                            (k as f32 / (strands - 1) as f32 - 0.5) * jr * 1.5;
                        let len = jry * (2.4 + rand(seed, 80 + k as u64) * 1.8);
                        let phase = rand(seed, 90 + k as u64) * tau;
                        for seg in 0..4u32 {
                            let t0 = seg as f32 / 4.0;
                            let t1 = (seg as f32 + 1.0) / 4.0;
                            let wig =
                                |t: f32| (t * 3.0 + phase).sin() * jr * 0.20;
                            let a0 =
                                (jx + off + wig(t0), jy + jry * 0.3 + len * t0);
                            let a1 =
                                (jx + off + wig(t1), jy + jry * 0.3 + len * t1);
                            let d = capsule(
                                px,
                                py,
                                a0.0,
                                a0.1,
                                a1.0,
                                a1.1,
                                (jr * 0.05 * (1.0 - t0 * 0.6)).max(1.0),
                            );
                            let c = cover(d) * (0.36 - 0.28 * t0);
                            if c > 0.0 {
                                color = color.mix(tentacle_color, c);
                            }
                        }
                    }

                    // 伞盖：上半是椭圆，下沿带一道波浪形的裙边。
                    let hem = jy
                        + jry * 0.30
                        + ((px - jx) / jr * tau * 2.6).sin() * jry * 0.12;
                    let bell = ellipse(px, py, jx, jy, jr, jry).max(py - hem);
                    let bc = cover(bell);
                    if bc > 0.0 {
                        let shade =
                            ((py - (jy - jry)) / (jry * 2.0)).clamp(0.0, 1.0);
                        color = color
                            .over(bell_top.mix(bell_deep, shade), bc * 0.62);
                        // 伞内四道筋，顺着伞盖往下收。
                        for k in 0..4u32 {
                            let off = (k as f32 / 3.0 - 0.5) * jr * 1.1;
                            let rib = capsule(
                                px,
                                py,
                                jx + off,
                                jy - jry * 0.62,
                                jx + off * 0.72,
                                jy + jry * 0.24,
                                (jr * 0.030).max(1.0),
                            );
                            color =
                                color.mix(bell_deep, cover(rib) * bc * 0.55);
                        }
                        // 伞顶一抹高光。
                        let cap = ellipse(
                            px,
                            py,
                            jx - jr * 0.18,
                            jy - jry * 0.30,
                            jr * 0.46,
                            jry * 0.40,
                        );
                        color =
                            color.over(glow_color, cover(cap).min(bc) * 0.15);
                        // 裙边提亮一档。
                        let span = (1.0 - ((px - jx) / jr).powi(2)).max(0.0);
                        let rim =
                            (1.0 - ((py - hem).abs() / 2.0)).max(0.0) * span;
                        color = color.over(glow_color, rim * 0.10);
                    }
                }
            }

            // 近礁：压在最前面，鱼群和水母会被它挡住一截。
            let nt = near_top[col];
            if py > nt {
                let id = near_id[col];
                let inside_hole = id == 1
                    && ellipse(px, py, hole_x, hole_y, hole_rx, hole_ry) < 0.0;
                if !inside_hole {
                    let deep = ((py - nt) / (hf * 0.26)).clamp(0.0, 1.0);
                    let rock = near_rock[id as usize % near_rock.len()]
                        .mix(abyss, deep * 0.70);
                    color = color.mix(rock, (py - nt).clamp(0.0, 1.0));
                    let rim = (1.0 - (py - nt) / (min_side * 0.004)).max(0.0);
                    color = color.over(shaft_color, rim * rim * 0.13);
                } else {
                    // 石孔边缘留一线亮边，孔里透出后面的水。
                    let hd = ellipse(px, py, hole_x, hole_y, hole_rx, hole_ry);
                    let edge = (1.0 - hd.abs() / 2.2).max(0.0);
                    color = color.over(shaft_color, edge * edge * 0.16);
                }
            }

            // 海鳗：一节节身子扭着滑过，头在最前面。
            {
                let dx = px - moray[0].0;
                let dy = py - moray[0].1;
                if dx.abs() < wf * 0.30 && dy.abs() < hf * 0.16 {
                    let mut md = f32::INFINITY;
                    for w in moray.windows(2) {
                        md = md.min(capsule(
                            px, py, w[0].0, w[0].1, w[1].0, w[1].1, moray_r,
                        ));
                    }
                    let a = cover(md);
                    if a > 0.0 {
                        color = color.mix(moray_color, a);
                        let head = moray[moray.len() - 1];
                        let hd = ellipse(
                            px,
                            py,
                            head.0 + moray_r * 0.35,
                            head.1,
                            moray_r * 1.05,
                            moray_r * 0.85,
                        );
                        color = color.mix(moray_color, cover(hd) * 0.95);
                        let eye = ellipse(
                            px,
                            py,
                            head.0 + moray_r * 0.55,
                            head.1 - moray_r * 0.30,
                            moray_r * 0.22,
                            moray_r * 0.22,
                        );
                        color = color.mix(eye_pale, cover(eye) * 0.85);
                        let jaw = capsule(
                            px,
                            py,
                            head.0 + moray_r * 0.20,
                            head.1 + moray_r * 0.45,
                            head.0 + moray_r * 1.20,
                            head.1 + moray_r * 0.30,
                            moray_r * 0.12,
                        );
                        color = color.mix(mouth_color, cover(jaw) * 0.75);
                    }
                }
            }

            // 假山：近礁脚边堆着的圆石，顶上一线水光。
            for (bx, by, br) in &boulders {
                let dx = px - *bx;
                let dy = py - *by;
                if dx.abs() > br * 1.2 || dy.abs() > br * 1.2 {
                    continue;
                }
                let bd = ellipse(dx, dy, 0.0, 0.0, *br, *br * 0.86);
                let a = cover(bd);
                if a > 0.0 {
                    let shade =
                        ((dy / (br * 0.86) + 1.0) * 0.5).clamp(0.0, 1.0);
                    color =
                        color.mix(boulder_color.mix(abyss, shade * 0.55), a);
                    let rim = (1.0 - (dy + br * 0.72).abs() / (br * 0.34))
                        .max(0.0)
                        * (1.0 - (dx / br).powi(2)).max(0.0);
                    color = color.over(shaft_color, rim * rim * 0.14);
                }
            }

            put(image, x, y, color, 1.5, seed);
        }
    }

    // 气泡：几串往上飘的小圆环，越往上越稀。
    let bubble_color = RgbF::hsl(hue - 30.0, 0.20, 0.80);
    for k in 0..4u64 {
        let x0 = (0.12 + rand(seed, 500 + k) * 0.72) * wf;
        let y0 = (0.62 + rand(seed, 510 + k) * 0.26) * hf;
        let count = 5 + (rand(seed, 520 + k) * 4.0) as u32;
        for b in 0..count {
            let slot = k * 16 + b as u64;
            let bx = x0 + (rand(seed, 530 + slot) - 0.5) * min_side * 0.030;
            let by = y0
                - b as f32 * hf * 0.034
                - rand(seed, 540 + slot) * hf * 0.010;
            let r =
                (min_side * (0.004 + rand(seed, 550 + slot) * 0.005)).max(1.0);
            let reach = r + 2.0;
            let xi0 = (bx - reach).max(0.0) as u32;
            let xi1 = ((bx + reach).min(wf - 1.0)) as u32;
            let yi0 = (by - reach).max(0.0) as u32;
            let yi1 = ((by + reach).min(hf - 1.0)) as u32;
            for yy in yi0..=yi1 {
                for xx in xi0..=xi1 {
                    let d = ((xx as f32 - bx).powi(2)
                        + (yy as f32 - by).powi(2))
                    .sqrt()
                        - r;
                    let ring = (1.0 - d.abs() / 1.2).max(0.0);
                    if ring > 0.0 {
                        blend(image, xx, yy, bubble_color, ring * 0.28);
                    }
                }
            }
        }
    }

    // 悬浮颗粒：细碎的光点，越靠下越稀。光点不能是硬边单像素——在一片
    // 近黑的水里，一个孤零零的亮点看着就像坏点；给它一小团柔光才像碎屑。
    let dust = RgbF::hsl(hue + 30.0, 0.24, 0.78);
    for k in 0..56u64 {
        let x = (rand(seed, 200 + k * 3) * wf).round();
        let y = (rand(seed, 201 + k * 3) * hf).round();
        let alpha = 0.10 + rand(seed, 202 + k * 3) * 0.26;
        if x >= 0.0 && y >= 0.0 && (x as u32) < width && (y as u32) < height {
            let cx = x as i32;
            let cy = y as i32;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let px = cx + dx;
                    let py = cy + dy;
                    if px < 0 || py < 0 {
                        continue;
                    }
                    if px as u32 >= width || py as u32 >= height {
                        continue;
                    }
                    let dd = ((dx * dx + dy * dy) as f32).sqrt();
                    let a = (1.0 - dd / 1.8).max(0.0) * alpha;
                    if a > 0.0 {
                        blend(image, px as u32, py as u32, dust, a);
                    }
                }
            }
        }
    }
}