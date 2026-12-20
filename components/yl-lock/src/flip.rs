//! 翻页时钟的数字位状态。
//!
//! 六个数字位各自是一张卡片：值变了就记下旧值、启动一次翻转补间，绘制层
//! 按补间进度把旧数字的上半张 / 下半张折下去。状态与绘制分离，所以「走到
//! 第几秒该翻哪几位」可以在任意平台断言，不需要屏幕。

use yl_ui::motion::{Easing, Tween};
use yl_ui::Durations;

use crate::clock::Clock;

/// 单次翻转时长的默认值：取 M3 `medium2`，太长会让人觉得时间慢半拍，
/// 太短则看不清翻转过程。运行时可由 `motion.durations` 缩放。
///
/// 公开出去是给绘制层单测定位「翻到正中」用的，不要拿它当通用时长。
pub const FLIP_MS: u32 = Durations::standard().medium2;

/// 一位数字的翻转状态。
#[derive(Clone, Copy, Debug)]
struct Digit {
    /// 当前显示的值（翻完之后就是这个）。
    current: u8,
    /// 翻转前的值，翻完即与 `current` 同步。
    previous: u8,
    /// 正在进行的翻转补间，`None` 表示静止。
    flip: Option<Tween>,
}

impl Digit {
    fn new(value: u8) -> Self {
        Self {
            current: value,
            previous: value,
            flip: None,
        }
    }

    /// 换值：值没变就什么都不做，变了就重开一次翻转。
    ///
    /// 翻页是机械动作：纸片匀速折下去才像日历，所以这里保持线性推进，
    /// M3 的强调曲线留给界面过渡，不套在物理翻折上。
    fn set(&mut self, value: u8, duration_ms: u32) -> bool {
        if value == self.current {
            return false;
        }
        self.previous = self.current;
        self.current = value;
        self.flip = Some(Tween::new(0.0, 1.0, duration_ms, Easing::Linear));
        true
    }

    fn advance(&mut self, dt_ms: f32) -> bool {
        let Some(flip) = self.flip.as_mut() else {
            return false;
        };
        flip.advance(dt_ms);
        if flip.done() {
            self.flip = None;
            // 翻完这一位就只剩当前值：旧值必须同步，否则下次翻页会从
            // 上一个旧数字开始折，画面闪回。
            self.previous = self.current;
            return false;
        }
        true
    }

    fn progress(&self) -> Option<f32> {
        self.flip.as_ref().map(Tween::value)
    }
}

/// 翻页时钟：六个数字位 + 最近一次时间。
pub struct FlipClock {
    digits: [Digit; 6],
    time: Clock,
    /// 单次翻转时长（毫秒），随 `motion.durations` 缩放。
    flip_ms: u32,
}

impl FlipClock {
    /// 用默认时长建表。
    pub fn new(time: Clock) -> Self {
        Self::with_duration(time, FLIP_MS)
    }

    /// 用指定翻转时长建表；锁屏把配置里的时长令牌传进来。
    pub fn with_duration(time: Clock, flip_ms: u32) -> Self {
        let digits = time.digits();
        Self {
            digits: [
                Digit::new(digits[0]),
                Digit::new(digits[1]),
                Digit::new(digits[2]),
                Digit::new(digits[3]),
                Digit::new(digits[4]),
                Digit::new(digits[5]),
            ],
            time,
            flip_ms: flip_ms.max(1),
        }
    }

    /// 当前时间（日期文本也从这里取）。
    pub fn time(&self) -> &Clock {
        &self.time
    }

    /// 推进到新时间，返回是否有数字位开始翻转（需要重绘）。
    pub fn set_time(&mut self, time: Clock) -> bool {
        self.time = time;
        let digits = time.digits();
        let mut changed = false;
        for (slot, value) in self.digits.iter_mut().zip(digits) {
            changed |= slot.set(value, self.flip_ms);
        }
        changed
    }

    /// 直接跳到新时间，不起翻页动画。
    ///
    /// 抽屉已经抽走时时钟根本看不见，这时若还按秒起翻页，翻转补间永远等不到
    /// [`FlipClock::advance`]（抽屉不在屏幕上就没必要每帧推进），数字会停在
    /// 折了一半的状态，唤醒回去时画面直接错位。
    pub fn jump_to(&mut self, time: Clock) {
        self.time = time;
        let digits = time.digits();
        for (slot, value) in self.digits.iter_mut().zip(digits) {
            *slot = Digit::new(value);
        }
    }

    /// 推进翻转动画，返回是否还有数字位在翻。
    pub fn advance(&mut self, dt_ms: f32) -> bool {
        let mut animating = false;
        for slot in self.digits.iter_mut() {
            animating |= slot.advance(dt_ms);
        }
        animating
    }

    pub fn is_animating(&self) -> bool {
        self.digits.iter().any(|slot| slot.flip.is_some())
    }

    /// 六位的翻转进度，调试用。
    pub fn debug_progress(&self) -> [Option<f32>; 6] {
        let mut out = [None; 6];
        for (index, slot) in self.digits.iter().enumerate() {
            out[index] = slot.progress();
        }
        out
    }

    /// 第 `index` 位的（当前值、旧值、翻转进度）。
    ///
    /// 进度为 `None` 时这一位静止，绘制层直接画整张卡片即可。
    pub fn digit(&self, index: usize) -> (u8, u8, Option<f32>) {
        let slot = self.digits[index.min(5)];
        (slot.current, slot.previous, slot.progress())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(hour: u8, minute: u8, second: u8) -> Clock {
        Clock {
            hour,
            minute,
            second,
            ..Clock::default()
        }
    }

    #[test]
    fn first_time_does_not_flip() {
        let mut clock = FlipClock::new(at(12, 34, 56));
        assert!(!clock.set_time(at(12, 34, 56)));
        assert!(!clock.is_animating());
        assert_eq!(clock.digit(0), (1, 1, None));
    }

    #[test]
    fn ticking_one_second_flips_only_the_last_digit() {
        let mut clock = FlipClock::new(at(12, 34, 56));
        assert!(clock.set_time(at(12, 34, 57)));
        assert!(clock.is_animating());
        // 秒个位从 6 翻到 7，其余五位保持不动
        assert_eq!(clock.digit(5), (7, 6, Some(0.0)));
        for index in 0..5 {
            assert_eq!(clock.digit(index).2, None, "第 {index} 位不该翻");
        }
    }

    #[test]
    fn carry_flips_several_digits_at_once() {
        let mut clock = FlipClock::new(at(12, 34, 59));
        assert!(clock.set_time(at(12, 35, 0)));
        let flipping = (0..6).filter(|i| clock.digit(*i).2.is_some()).count();
        assert_eq!(flipping, 3, "秒十、秒个、分个 三位同时翻");
    }

    #[test]
    fn flip_settles_after_duration() {
        let mut clock = FlipClock::new(at(12, 34, 56));
        clock.set_time(at(12, 34, 57));
        assert!(clock.advance(100.0), "100ms 时仍在翻");
        assert!(!clock.advance(300.0), "累计超过时长后这一帧收敛");
        assert!(!clock.is_animating());
        assert_eq!(clock.digit(5), (7, 7, None));
    }

    #[test]
    fn custom_duration_controls_flip_length() {
        let mut clock = FlipClock::with_duration(at(12, 34, 56), 100);
        clock.set_time(at(12, 34, 57));
        assert!(clock.advance(60.0), "60ms 时仍在翻");
        assert!(!clock.advance(60.0), "累计 120ms 已超过 100ms 时长");
        assert!(!clock.is_animating());
        assert_eq!(clock.digit(5), (7, 7, None));
    }

    #[test]
    fn restarting_a_flip_uses_the_value_on_screen() {
        let mut clock = FlipClock::new(at(12, 34, 56));
        clock.set_time(at(12, 34, 57));
        // 翻到一半又来新值：旧值取「此刻已经显示的那个」，否则画面会闪回 6
        clock.set_time(at(12, 34, 58));
        assert_eq!(clock.digit(5), (8, 7, Some(0.0)));
    }
}
