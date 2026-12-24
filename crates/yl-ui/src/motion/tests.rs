//! 动画原语的单元测试：缓动曲线、弹簧、帧驱动与光标相位。
//!
//! 这一层全是纯数学，测试只断言「端点必达、单调、收敛后不再请求新帧」这几条
//! 不变量，不比对具体曲线形状——形状属于视觉调参，改样式不该让测试红。

use std::time::{Duration, Instant};

use yl_core::config::{Motion as MotionConfig, MotionScheme};

use crate::geom::{Insets, Radii, Rect};
use crate::paint::Color;
use crate::style::Durations;

use super::*;

fn radii_all(r: f32) -> Radii {
    [r; 4]
}

#[test]
fn caret_blinks_on_a_one_second_phase() {
    // 亮一秒、灭一秒：半周期内的任意时刻都不该翻转。
    assert!(caret_lit(0));
    assert!(caret_lit(CARET_BLINK_MS - 1));
    assert!(!caret_lit(CARET_BLINK_MS));
    assert!(!caret_lit(CARET_BLINK_MS * 2 - 1));
    assert!(caret_lit(CARET_BLINK_MS * 2));
}

#[test]
fn caret_remaining_lands_on_the_flip() {
    // 下一次唤醒必须落在相位边界上，不能睡过整个周期。
    assert_eq!(caret_remaining(0), CARET_BLINK_MS as u32);
    assert_eq!(caret_remaining(400), 600);
    assert_eq!(caret_remaining(CARET_BLINK_MS), CARET_BLINK_MS as u32);
    // 边界上不能返回 0，否则主循环会空转。
    assert!(caret_remaining(CARET_BLINK_MS - 1) >= 1);
}

#[test]
fn easing_hits_endpoints() {
    for easing in [
        Easing::Linear,
        Easing::EaseOutCubic,
        Easing::EaseOutExpo,
        Easing::Emphasized,
        Easing::EmphasizedDecelerate,
        Easing::EmphasizedAccelerate,
        Easing::StandardDecelerate,
        Easing::StandardAccelerate,
    ] {
        assert_eq!(easing.apply(0.0), 0.0, "{easing:?} 起点不为 0");
        assert_eq!(easing.apply(1.0), 1.0, "{easing:?} 终点不为 1");
    }
}

#[test]
fn accelerate_curves_are_back_loaded() {
    // 退场曲线必须先慢后快：元素「起步时还在」，然后加速离开。
    for easing in [Easing::EmphasizedAccelerate, Easing::StandardAccelerate] {
        let mut previous = 0.0;
        for step in 0..=100 {
            let t = step as f32 / 100.0;
            let value = easing.apply(t);
            assert!(value >= previous, "{easing:?} 在 t={t} 处回退");
            previous = value;
        }
        assert!(easing.apply(0.5) < 0.5, "{easing:?} 应该先慢后快");
    }
    assert!(
        Easing::StandardDecelerate.apply(0.5) > 0.5,
        "进场曲线应该先快后慢"
    );
}

#[test]
fn ease_out_curves_are_monotonic_and_front_loaded() {
    for easing in [Easing::EaseOutCubic, Easing::Emphasized] {
        let mut previous = 0.0;
        for step in 0..=100 {
            let t = step as f32 / 100.0;
            let value = easing.apply(t);
            assert!(value >= previous, "{easing:?} 在 t={t} 处回退");
            previous = value;
        }
        assert!(easing.apply(0.5) > 0.5, "{easing:?} 应该先快后慢");
    }
}

#[test]
fn interpolate_covers_geometry_and_color() {
    let a = Rect::new(0.0, 0.0, 10.0, 10.0);
    let b = Rect::new(10.0, 20.0, 30.0, 40.0);
    assert_eq!(a.lerp(b, 0.0), a);
    assert_eq!(a.lerp(b, 1.0), b);
    assert_eq!(a.lerp(b, 0.5), Rect::new(5.0, 10.0, 20.0, 25.0));

    let insets = Insets::all(4.0).lerp(Insets::all(8.0), 0.5);
    assert_eq!(insets.top, 6.0);

    let radii = radii_all(4.0).lerp(radii_all(12.0), 0.5);
    assert_eq!(radii[0], 8.0);

    let color = Color::rgb(0, 0, 0).lerp(Color::rgb(255, 255, 255), 0.5);
    assert_eq!(color.r, 128);
}

#[test]
fn spring_converges_to_target() {
    let mut spring = Spring::new(320.0, 0.82, 0.0);
    spring.set_target(1.0);
    for _ in 0..120 {
        spring.step(1.0 / 120.0);
    }
    assert!(spring.is_settled(), "一秒后应停稳");
    assert_eq!(spring.value(), 1.0, "停稳后应吸附到目标");
}

#[test]
fn spring_with_critical_damping_does_not_overshoot() {
    let mut spring = Spring::new(320.0, 1.0, 0.0);
    spring.set_target(1.0);
    for _ in 0..120 {
        let value = spring.step(1.0 / 120.0);
        assert!(value <= 1.0001, "临界阻尼不应过冲：{value}");
    }
}

#[test]
fn spring_with_low_damping_overshoots() {
    let mut spring = Spring::new(320.0, 0.3, 0.0);
    spring.set_target(1.0);
    let mut peak: f32 = 0.0;
    for _ in 0..120 {
        peak = peak.max(spring.step(1.0 / 120.0));
    }
    assert!(peak > 1.02, "低阻尼应有回弹：{peak}");
}

#[test]
fn spring_step_clamps_large_dt() {
    let mut spring = Spring::new(320.0, 0.82, 0.0);
    spring.set_target(100.0);
    spring.step(5.0);
    assert!(spring.value() <= 100.0, "大 dt 不应冲过目标");
}

#[test]
fn settled_spring_ignores_steps() {
    let mut spring = Spring::settled(320.0, 0.82, 1.0);
    assert!(spring.is_settled());
    assert_eq!(spring.step(0.1), 1.0);
}

#[test]
fn tween_reaches_target_at_duration() {
    let mut tween = Tween::new(0.0, 1.0, 200, Easing::EaseOutCubic);
    let half = tween.advance(100.0);
    assert!(half > 0.5, "缓出应超过线性进度：{half}");
    assert!(!tween.done());
    tween.advance(100.0);
    assert!(tween.done());
    assert_eq!(tween.value(), 1.0);
}

#[test]
fn tween_finished_is_still() {
    let tween = Tween::finished(0.6);
    assert!(tween.done());
    assert_eq!(tween.value(), 0.6);
}

#[test]
fn tween_retarget_starts_from_current_value() {
    let mut tween = Tween::new(0.0, 1.0, 200, Easing::Linear);
    tween.advance(100.0);
    let current = tween.value();
    tween.retarget(0.0, 200, Easing::Linear);
    assert_eq!(tween.value(), current);
    assert!(!tween.done());
}

#[test]
fn motion_spec_disables_animation_when_reduce_motion() {
    let config = MotionConfig {
        reduce_motion: true,
        ..MotionConfig::default()
    };
    let spec = MotionSpec::from_config(&config);
    assert!(!spec.animated);

    let spring = spec.spring(0.0, 1.0);
    assert!(spring.is_settled());
    assert_eq!(spring.value(), 1.0);

    let tween = spec.tween(0.0, 1.0, 200, Easing::Emphasized);
    assert!(tween.done());
}

#[test]
fn enter_and_exit_use_duration_tokens() {
    let durations = Durations::standard();
    let spec = MotionSpec::from_config(&MotionConfig::default());
    let mut enter = spec.enter();
    assert!(!enter.done());
    assert_eq!(enter.value(), 0.0);
    enter.advance(durations.medium2 as f32);
    assert!(enter.done(), "进场时长应取自 medium2");
    assert_eq!(enter.value(), 1.0);

    let mut exit = spec.exit();
    assert!(!exit.done());
    assert_eq!(exit.value(), 1.0, "退场从完全实心开始");
    exit.advance(durations.short4 as f32);
    assert!(exit.done(), "退场时长应取自 short4");
    assert_eq!(exit.value(), 0.0);
    assert!(durations.short4 < durations.medium2, "退场必须比进场短");
}

#[test]
fn enter_snaps_when_motion_is_off() {
    let spec = MotionSpec::still();
    assert!(spec.enter().done());
    assert_eq!(spec.enter().value(), 1.0, "关掉动画就直接实心");
    assert!(spec.exit().done());
}

#[test]
fn durations_follow_config_mode() {
    use yl_core::config::MotionDurations;

    let standard = Durations::standard();
    let mut config = MotionConfig {
        durations: MotionDurations::Gentle,
        ..MotionConfig::default()
    };
    let gentle = MotionSpec::from_config(&config).durations();
    assert!(
        gentle.medium2 > standard.medium2,
        "gentle 应该更慢：{} vs {}",
        gentle.medium2,
        standard.medium2
    );

    config.durations = MotionDurations::Snappy;
    let snappy = MotionSpec::from_config(&config).durations();
    assert!(
        snappy.medium2 < standard.medium2,
        "snappy 应该更快：{} vs {}",
        snappy.medium2,
        standard.medium2
    );

    // 各档比例不能被打乱：退场始终比进场短。
    for set in [standard, gentle, snappy] {
        assert!(set.short4 < set.medium2);
        assert!(set.short1 < set.short2);
        assert!(set.short3 < set.medium2);
    }
}

#[test]
fn follow_is_frame_rate_independent() {
    let spec = MotionSpec::from_config(&MotionConfig::default());
    let mut at_60 = 0.0;
    let mut at_120 = 0.0;
    for _ in 0..60 {
        spec.follow(&mut at_60, 1.0, 1.0 / 60.0);
    }
    for _ in 0..120 {
        spec.follow(&mut at_120, 1.0, 1.0 / 120.0);
    }
    assert!((at_60 - at_120).abs() < 0.01, "帧率不同结果应接近");
    assert!((at_60 - 1.0).abs() < 0.05, "一秒后应接近目标");
}

#[test]
fn hover_set_rises_toward_target() {
    let spec = MotionSpec::from_config(&MotionConfig::default());
    let mut set = HoverSet::new(spec);
    let start = Instant::now();
    set.sync(3, Some(1), start);
    assert_eq!(set.value(1), 0.0, "首帧只立目标，还没推进");

    let mut now = start;
    for _ in 0..5 {
        now += Duration::from_millis(16);
        set.sync(3, Some(1), now);
    }
    assert!(
        set.value(1) > 0.5,
        "约 80ms 后应过半，实际 {}",
        set.value(1)
    );
    assert!(set.value(1) < 1.0, "此时还不该收敛");
    assert_eq!(set.value(0), 0.0);
    assert!(set.is_animating());
}

#[test]
fn hover_set_settles_and_reports_idle() {
    let spec = MotionSpec::from_config(&MotionConfig::default());
    let mut set = HoverSet::new(spec);
    let start = Instant::now();
    let mut now = start;
    for _ in 0..120 {
        now += Duration::from_millis(16);
        set.sync(2, Some(0), now);
    }
    assert_eq!(set.value(0), 1.0, "两秒足够收敛");
    assert!(!set.is_animating(), "收敛后不应再请求帧");

    // 指针移开，目标归零后同样会收敛
    for _ in 0..120 {
        now += Duration::from_millis(16);
        set.sync(2, None, now);
    }
    assert_eq!(set.value(0), 0.0);
    assert!(!set.is_animating());
}

#[test]
fn hover_set_shrinks_with_fewer_controls() {
    let spec = MotionSpec::from_config(&MotionConfig::default());
    let mut set = HoverSet::new(spec);
    let now = Instant::now();
    set.sync(5, Some(4), now);
    set.sync(2, None, now + Duration::from_millis(16));
    assert_eq!(set.values().len(), 2);
    assert_eq!(set.value(4), 0.0, "越界下标应回落到 0");
}

#[test]
fn hover_set_jumps_when_motion_is_off() {
    let mut set = HoverSet::new(MotionSpec::still());
    let now = Instant::now();
    set.sync(2, Some(0), now);
    set.sync(2, Some(0), now + Duration::from_millis(16));
    assert_eq!(set.value(0), 1.0, "关掉动画后应立刻到位");
    assert!(!set.is_animating());
}

#[test]
fn hover_set_clear_releases_slots() {
    let spec = MotionSpec::from_config(&MotionConfig::default());
    let mut set = HoverSet::new(spec);
    set.sync(4, Some(2), Instant::now());
    assert_eq!(set.values().len(), 4);
    set.clear();
    assert!(set.values().is_empty());
    assert!(!set.is_animating());
}

#[test]
fn feedback_set_tracks_hover_and_press_separately() {
    let spec = MotionSpec::from_config(&MotionConfig::default());
    let mut set = FeedbackSet::new(spec);
    let start = Instant::now();
    set.sync(2, Some(0), Some(1), start);
    assert_eq!(set.get(0), Feedback::REST, "首帧只立目标");
    assert_eq!(set.get(1), Feedback::REST);

    let mut now = start;
    for _ in 0..120 {
        now += Duration::from_millis(16);
        set.sync(2, Some(0), Some(1), now);
    }
    let hovered = set.get(0);
    let pressed = set.get(1);
    assert_eq!(hovered.hover, 1.0, "悬停项应完全悬停");
    assert_eq!(hovered.press, 0.0, "悬停项不应有按下进度");
    assert_eq!(pressed.press, 1.0, "按下项应完全按下");
    assert!(!set.is_animating(), "收敛后不应再请求帧");
}

#[test]
fn feedback_set_press_is_faster_than_hover() {
    let spec = MotionSpec::from_config(&MotionConfig::default());
    let mut set = FeedbackSet::new(spec);
    let start = Instant::now();
    set.sync(1, Some(0), Some(0), start);
    let mut now = start;
    for _ in 0..3 {
        now += Duration::from_millis(16);
        set.sync(1, Some(0), Some(0), now);
    }
    let feedback = set.get(0);
    assert!(
        feedback.press > feedback.hover,
        "同样时间按下应比悬停走得更远：press={} hover={}",
        feedback.press,
        feedback.hover
    );
}

#[test]
fn feedback_set_jumps_when_motion_is_off() {
    let mut set = FeedbackSet::new(MotionSpec::still());
    let now = Instant::now();
    set.sync(1, Some(0), Some(0), now);
    set.sync(1, Some(0), Some(0), now + Duration::from_millis(16));
    assert_eq!(set.get(0), Feedback::PRESS, "关掉动画后应立刻到位");
    assert!(!set.is_animating());
}

#[test]
fn feedback_from_hover_matches_legacy_states() {
    assert_eq!(Feedback::from_hover(false), Feedback::REST);
    assert_eq!(Feedback::from_hover(true), Feedback::HOVER);
    assert_eq!(Feedback::PRESS.hover, Feedback::HOVER.hover);
}

#[test]
fn value_set_follows_targets_independently() {
    let spec = MotionSpec::from_config(&MotionConfig::default());
    let mut set = ValueSet::new(spec);
    let start = Instant::now();
    set.sync(&[0.0, 1.0], start);
    assert!(set.is_animating(), "首帧只立目标");

    let mut now = start;
    for _ in 0..10 {
        now += Duration::from_millis(16);
        set.sync(&[0.0, 1.0], now);
    }
    // 槽位各走各的：本来就在目标上的那一路不该被别的槽位带跑。
    assert_eq!(set.value(0), 0.0, "目标为 0 的槽位应保持不动");
    let second = set.value(1);
    assert!(
        second > 0.0 && second < 1.0,
        "目标为 1 的槽位应在途中：{second}"
    );
}

#[test]
fn value_set_resizes_and_settles() {
    let spec = MotionSpec::from_config(&MotionConfig::default());
    let mut set = ValueSet::new(spec);
    let now = Instant::now();
    set.sync(&[1.0, 0.0, 1.0], now);
    set.settle();
    assert_eq!(set.values(), &[1.0, 0.0, 1.0]);
    assert!(!set.is_animating());

    // 槽位变少后多余的值直接丢弃，不会残留上一个列表的状态。
    set.sync(&[0.0], now + Duration::from_millis(16));
    assert_eq!(set.values().len(), 1, "多余槽位应被裁掉");
    assert!(set.value(0) < 1.0, "保留的槽位朝新目标收敛");
    assert_eq!(set.value(5), 0.0, "越界下标返回 0 而不是 panic");
}

#[test]
fn value_set_jumps_when_motion_is_off() {
    let mut set = ValueSet::new(MotionSpec::still());
    let now = Instant::now();
    set.sync(&[1.0], now);
    set.sync(&[1.0], now + Duration::from_millis(16));
    assert_eq!(set.value(0), 1.0, "关掉动画后应立刻到位");
    assert!(!set.is_animating());
}

#[test]
fn spring_set_eases_in_instead_of_jumping() {
    let spec = MotionSpec::from_config(&MotionConfig::default());
    let mut set = SpringSet::new(spec);
    let start = Instant::now();
    set.sync(&[1.0], start);
    assert!(set.is_animating(), "首帧只立目标");

    let mut now = start;
    let mut first = 0.0;
    for index in 0..8 {
        now += Duration::from_millis(16);
        set.sync(&[1.0], now);
        if index == 0 {
            first = set.value(0);
        }
    }
    // 弹簧从静止起步：第一帧不该吃掉太多路程，否则看起来就是「闪过去」。
    assert!(first > 0.0 && first < 0.2, "起步应平缓：{first}");
    let middle = set.value(0);
    assert!(
        middle > 0.0 && middle < 1.0,
        "约 130ms 后仍在途中：{middle}"
    );

    for _ in 0..120 {
        now += Duration::from_millis(16);
        set.sync(&[1.0], now);
    }
    assert_eq!(set.value(0), 1.0, "弹簧应停在目标上");
    assert!(!set.is_animating(), "停稳后不应再请求帧");
}

#[test]
fn spring_set_jumps_when_motion_is_off() {
    let mut set = SpringSet::new(MotionSpec::still());
    let now = Instant::now();
    set.sync(&[1.0], now);
    assert_eq!(set.value(0), 1.0, "关掉动画后应立刻到位");
    assert!(!set.is_animating());
}

#[test]
fn spring_set_seed_keeps_progress() {
    let spec = MotionSpec::from_config(&MotionConfig::default());
    let mut set = SpringSet::new(spec);
    let start = Instant::now();
    set.sync(&[1.0], start);
    let mut now = start;
    for _ in 0..4 {
        now += Duration::from_millis(16);
        set.sync(&[1.0], now);
    }
    let progress = set.value(0);
    set.seed(&[progress]);
    assert_eq!(set.values(), &[progress], "重播种应保留当前进度");
    assert!(!set.is_animating(), "重播种后从原处接着走，不重播");
}

#[test]
fn slide_moves_between_indices_and_settles() {
    let spec = MotionSpec::from_config(&MotionConfig::default());
    let mut slide = Slide::new(spec);
    let start = Instant::now();
    slide.sync(3.0, start);
    assert_eq!(slide.value(), 0.0, "首帧只立目标");
    assert!(slide.is_animating());

    let mut now = start;
    for _ in 0..10 {
        now += Duration::from_millis(16);
        slide.sync(3.0, now);
    }
    let middle = slide.value();
    assert!(middle > 0.0 && middle < 3.0, "应在两个下标之间：{middle}");

    for _ in 0..240 {
        now += Duration::from_millis(16);
        slide.sync(3.0, now);
    }
    assert_eq!(slide.value(), 3.0, "两秒足够收敛");
    assert!(!slide.is_animating(), "收敛后不应再请求帧");
}

#[test]
fn slide_jumps_when_motion_is_off() {
    let mut slide = Slide::new(MotionSpec::still());
    let now = Instant::now();
    slide.sync(2.0, now);
    assert_eq!(slide.value(), 2.0, "关掉动画后应立刻到位");
    assert!(!slide.is_animating());
}

#[test]
fn slide_snap_to_lands_without_animation() {
    let spec = MotionSpec::from_config(&MotionConfig::default());
    let mut slide = Slide::new(spec);
    slide.snap_to(4.0);
    assert_eq!(slide.value(), 4.0);
    assert!(!slide.is_animating());
}

#[test]
fn slide_rect_interpolates_between_neighbours() {
    let rects = [
        Rect::new(0.0, 0.0, 100.0, 30.0),
        Rect::new(0.0, 40.0, 100.0, 30.0),
        Rect::new(0.0, 80.0, 100.0, 30.0),
    ];
    assert_eq!(slide_rect(&rects, 0.0), Some(rects[0]));
    assert_eq!(slide_rect(&rects, 2.0), Some(rects[2]));
    let middle = slide_rect(&rects, 1.5).expect("两项之间应有矩形");
    assert_eq!(middle.y, 60.0, "应在第 1、2 项中间");
    assert_eq!(slide_rect(&rects, 9.0), Some(rects[2]), "越界应夹到末项");
    assert_eq!(slide_rect(&[], 0.0), None);
}

#[test]
fn frame_driver_is_idle_without_changes() {
    let mut driver = FrameDriver::new(120);
    let now = Instant::now();
    assert!(driver.begin(now).is_some(), "首帧应该画");
    assert!(driver.idle());
    assert!(driver.begin(now).is_none(), "静止时不应再画");
    assert!(driver.next_in().is_none());
}

#[test]
fn frame_driver_reports_dt_and_schedules_next_frame() {
    let mut driver = FrameDriver::new(120);
    let now = Instant::now();
    driver.request();
    assert_eq!(driver.begin(now), Some(0.0), "首帧没有前一帧");
    driver.request();
    let later = now + Duration::from_millis(8);
    let dt = driver.begin(later).expect("脏了就该画");
    assert!((dt - 0.008).abs() < 1e-4);
    assert!(driver.next_in().is_none());

    driver.set_animating(true);
    assert!(driver.next_in().is_some());
    assert!(!driver.idle());
}

#[test]
fn frame_driver_clamps_long_gaps() {
    let mut driver = FrameDriver::new(60);
    let now = Instant::now();
    driver.request();
    driver.begin(now);
    driver.request();
    let dt = driver
        .begin(now + Duration::from_secs(3))
        .expect("脏了就该画");
    assert!(dt <= MAX_STEP + 1e-6, "长时间挂起后 dt 应被钳位：{dt}");
}

#[test]
fn fps_is_clamped_to_supported_range() {
    let mut driver = FrameDriver::new(1000);
    assert_eq!(driver.fps(), 240);
    driver.set_fps(10);
    assert_eq!(driver.fps(), 30);
}

#[test]
fn tokens_match_the_m3_tables() {
    // 数值逐字对齐 StandardMotionTokens / ExpressiveMotionTokens：
    // 标准方案是临界阻尼偏硬的弹簧，强调方案更软、欠阻尼。
    let standard = spatial_token(MotionScheme::Standard, Speed::Fast);
    assert_eq!((standard.stiffness, standard.damping), (1400.0, 0.9));
    let expressive = spatial_token(MotionScheme::Expressive, Speed::Default);
    assert_eq!((expressive.stiffness, expressive.damping), (380.0, 0.8));
    // 三档速度必须一档比一档软，抽屉取 Default 那档。
    let default = spatial_token(MotionScheme::Standard, Speed::Default);
    let slow = spatial_token(MotionScheme::Standard, Speed::Slow);
    assert!(standard.stiffness > default.stiffness);
    assert!(default.stiffness > slow.stiffness);
}

#[test]
fn drawer_slides_in_from_above_and_stops_asking_for_frames() {
    let spec = MotionSpec::from_config(&MotionConfig::default());
    let mut drawer = DrawerTransition::new(spec);
    assert!(!drawer.is_animating(), "新建的抽屉停在收起态");
    assert_eq!(drawer.progress(), 0.0);
    assert_eq!(drawer.offset(600.0), -600.0, "收起时整块在表面之外");

    drawer.open();
    assert!(drawer.is_open());
    assert!(drawer.is_animating(), "刚拉开时动画还没跑完");
    let start = Instant::now();
    assert!(drawer.sync(start), "首帧只记时间");
    let mut now = start;
    for _ in 0..80 {
        now += Duration::from_millis(16);
        if !drawer.sync(now) {
            break;
        }
    }
    assert_eq!(drawer.progress(), 1.0, "1.3s 内必须滑到位");
    assert_eq!(drawer.offset(600.0), 0.0, "展开态位移归零");
    assert!(!drawer.is_animating(), "收敛后必须回到阻塞，不再抢帧");
    assert!(!drawer.is_gone(), "展开态不能销毁表面");
}

#[test]
fn drawer_reverses_from_where_it_is() {
    // 退场演到一半反悔：从当前位置接着往回，不能先跳回收起态。
    let spec = MotionSpec::from_config(&MotionConfig::default());
    let mut drawer = DrawerTransition::new(spec);
    drawer.open();
    let start = Instant::now();
    drawer.sync(start);
    let mut now = start;
    for _ in 0..5 {
        now += Duration::from_millis(16);
        drawer.sync(now);
    }
    let mid = drawer.progress();
    assert!(mid > 0.0 && mid < 1.0, "半路上应该卡在中间：{mid}");

    drawer.close();
    assert!(drawer.is_closing());
    // 折返这一帧按更细的粒度推进：`defaultSpatial` 的刚度是 380，一个
    // 16ms 帧里本来就能走掉小半个行程，用 16ms 去量「位置连续」只会量到
    // 弹簧本身的快，量不到有没有被拽回起点。
    let next = now + Duration::from_millis(4);
    drawer.sync(next);
    let after = drawer.progress();
    assert!(after > 0.0, "不能一步跳回收起态：{mid} → {after}");
    assert!(
        (after - mid).abs() < 0.1,
        "折返必须从当前位置接着走：{mid} → {after}"
    );

    let before = drawer.progress();
    drawer.open();
    assert!(drawer.is_open());
    assert!(
        (drawer.progress() - before).abs() < 1e-6,
        "反悔不该把进度拽回起点：{before} → {}",
        drawer.progress()
    );
}

#[test]
fn drawer_without_animation_is_instant() {
    let mut drawer = DrawerTransition::new(MotionSpec::still());
    drawer.open();
    assert_eq!(drawer.progress(), 1.0, "关掉动画时一步到位");
    assert_eq!(drawer.offset(600.0), 0.0);
    assert!(!drawer.is_animating());
    drawer.close();
    assert_eq!(drawer.progress(), 0.0);
    assert_eq!(drawer.offset(600.0), -600.0);
    assert!(drawer.is_gone(), "没有动画时收起即结束");
}

#[test]
fn drawer_hit_testing_follows_the_slide() {
    // 整块内容平移，指针坐标按同一段位移逆变换，点下去仍落在原格子。
    let spec = MotionSpec::from_config(&MotionConfig::default());
    let mut drawer = DrawerTransition::new(spec);
    drawer.open();
    let start = Instant::now();
    drawer.sync(start);
    let mut now = start;
    for _ in 0..4 {
        now += Duration::from_millis(16);
        drawer.sync(now);
    }
    let offset = drawer.offset(600.0);
    assert!(
        offset < 0.0 && offset > -600.0,
        "半路上应该还在往上：{offset}"
    );
    let (lx, ly) = drawer.local_point(100.0, 40.0 + offset, 600.0);
    assert!((lx - 100.0).abs() < 1e-3);
    assert!((ly - 40.0).abs() < 1e-3, "逆变换必须抵消这段位移：{ly}");
}

#[test]
fn drawer_never_overshoots_past_the_open_position() {
    // 弹簧允许一点回弹，但位移夹在 `[0, 1]` 内，不该越过终态露出一条缝。
    let spec = MotionSpec::from_config(&MotionConfig::default());
    let mut drawer = DrawerTransition::new(spec);
    drawer.open();
    let start = Instant::now();
    drawer.sync(start);
    let mut now = start;
    for _ in 0..40 {
        now += Duration::from_millis(16);
        drawer.sync(now);
        assert!(
            drawer.offset(600.0) <= 0.0,
            "进度越界会让内容滑过终态：{}",
            drawer.progress()
        );
    }
}
