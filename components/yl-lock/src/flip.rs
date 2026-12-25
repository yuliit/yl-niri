//! 翻页时钟的数字位状态。
//!
//! 六个数字位各自是一张卡片：值变了就记下旧值、启动一次翻转，绘制层按进度
//! 把旧数字的上半张 / 下半张折下去。进度取墙钟：帧间隔只决定采样密度，不
//! 改变翻多久。按帧累加的话，主循环偶尔的慢帧会把翻页越拖越长，拖到下一秒
//! 的翻转接管时，画面就成了「卡住之后跳两个数字」。
//!
//! 进位链上的数字位错开起翻：59 → 00 时秒个位先折，秒十位、分个位依次跟上。
//! 同时起翻的话，三张卡片的折页在同一时刻并排出现，整块时钟糊成一团。
//!
//! 状态与绘制分离，所以「走到第几秒该翻哪几位」可以在任意平台断言，不需要
//! 屏幕。

use std::time::{Duration, Instant};

use yl_core::civil::{days_from_civil, SECS_PER_DAY};
use yl_ui::Durations;

use crate::clock::Clock;

/// 单次翻转时长的默认值：取 M3 `medium2`。
///
/// 太长会让人觉得时间慢半拍，太短则数字看不清，故取中等时长。
pub const FLIP_MS: u32 = Durations::standard().medium2;

/// 一次进行中的翻转：起点时刻、时长，以及最近一次推进算出的进度。
#[derive(Clone, Copy, Debug)]
struct Flip {
    /// 起翻时刻，可以晚于当前时刻（进位链上排队的位还没轮到）。
    start: Instant,
    duration: Duration,
    progress: f32,
}

impl Flip {
    fn new(start: Instant, duration_ms: u32) -> Self {
        Self {
            start,
            duration: Duration::from_millis(u64::from(duration_ms.max(1))),
            progress: 0.0,
        }
    }

    /// 按墙钟重算进度，返回是否已经翻完。
    fn sync(&mut self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.start);
        if elapsed >= self.duration {
            self.progress = 1.0;
            return true;
        }
        self.progress = elapsed.as_secs_f32() / self.duration.as_secs_f32();
        false
    }
}

/// 一位数字的翻转状态。
#[derive(Clone, Copy, Debug)]
struct Digit {
    /// 当前显示的值（翻完之后即这个）。
    current: u8,
    /// 翻转前的值，翻完即与 `current` 同步。
    previous: u8,
    /// 正在进行的翻转，`None` 表示静止。
    flip: Option<Flip>,
}

impl Digit {
    fn new(value: u8) -> Self {
        Self {
            current: value,
            previous: value,
            flip: None,
        }
    }

    /// 换值：值没变就什么都不做，变了就重开一次翻转；`flip` 为 `None` 时
    /// 直接落定，不起动画。
    fn set(&mut self, value: u8, flip: Option<Flip>) -> bool {
        if value == self.current {
            return false;
        }
        self.previous = match flip {
            Some(_) => self.current,
            None => value,
        };
        self.current = value;
        self.flip = flip;
        true
    }

    fn advance(&mut self, now: Instant) -> bool {
        let Some(flip) = self.flip.as_mut() else {
            return false;
        };
        if !flip.sync(now) {
            return true;
        }
        self.flip = None;
        // 翻完这一位就只剩当前值：旧值必须同步，否则下次翻页会从上一个
        // 旧数字开始折，画面闪回。
        self.previous = self.current;
        false
    }

    fn progress(&self) -> Option<f32> {
        self.flip.map(|flip| flip.progress)
    }
}

/// 进位链上相邻两位起翻的间隔。
///
/// 取翻转时长的三分之二：间隔等于时长会让五连进位拖过一秒，取得再短又回到
/// 多位同时折页。按这个比例，任意时刻最多两位在折。
fn carry_stagger(flip_ms: u32) -> u32 {
    (flip_ms.saturating_mul(2) / 3).max(1)
}

/// 两次时间之间差了几秒；用来判断中间是否掉过拍。
fn gap_seconds(from: Clock, to: Clock) -> i64 {
    fn of_day(clock: &Clock) -> i64 {
        i64::from(clock.hour) * 3_600
            + i64::from(clock.minute) * 60
            + i64::from(clock.second)
    }
    let days = days_from_civil(to.year, to.month, to.day)
        - days_from_civil(from.year, from.month, from.day);
    days * SECS_PER_DAY + of_day(&to) - of_day(&from)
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

    /// 推进到新时间，返回是否有数字位变了（需要重绘）。
    ///
    /// `now` 是这一拍的时刻：主循环把「等到整秒」的那段时间排除在补间之外，
    /// 否则第一帧就会吃掉好几帧的进度，看起来像翻得忽快忽慢。起翻时刻按进位
    /// 链错开：最低位立刻起翻，往高位每位推后一个 `carry_stagger`。
    pub fn set_time(&mut self, time: Clock, now: Instant) -> bool {
        // 中间掉过拍（例如机器挂起过）时跨了不止一秒：翻过去只会让人以为
        // 数字翻错了，直接落定。
        let duration = match gap_seconds(self.time, time) > 1 {
            true => None,
            false => Some(self.flip_ms),
        };
        self.time = time;
        let digits = time.digits();
        let stagger = u64::from(carry_stagger(self.flip_ms));
        let mut rank = 0;
        let mut changed = false;
        for index in (0..self.digits.len()).rev() {
            if digits[index] == self.digits[index].current {
                continue;
            }
            let start = now + Duration::from_millis(stagger * rank);
            let flip = duration.map(|ms| Flip::new(start, ms));
            changed |= self.digits[index].set(digits[index], flip);
            rank += 1;
        }
        changed
    }

    /// 直接跳到新时间，不起翻页动画。
    pub fn jump_to(&mut self, time: Clock) {
        self.time = time;
        let digits = time.digits();
        for (slot, value) in self.digits.iter_mut().zip(digits) {
            *slot = Digit::new(value);
        }
    }

    /// 推进翻转动画，返回是否还有数字位在翻。
    pub fn advance(&mut self, now: Instant) -> bool {
        let mut animating = false;
        for slot in self.digits.iter_mut() {
            animating |= slot.advance(now);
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

    fn ms(count: u64) -> Duration {
        Duration::from_millis(count)
    }

    #[test]
    fn first_time_does_not_flip() {
        let now = Instant::now();
        let mut clock = FlipClock::new(at(12, 34, 56));
        assert!(!clock.set_time(at(12, 34, 56), now));
        assert!(!clock.is_animating());
        assert_eq!(clock.digit(0), (1, 1, None));
    }

    #[test]
    fn ticking_one_second_flips_only_the_last_digit() {
        let now = Instant::now();
        let mut clock = FlipClock::new(at(12, 34, 56));
        assert!(clock.set_time(at(12, 34, 57), now));
        assert!(clock.is_animating());
        // 秒个位从 6 翻到 7，其余五位保持不动
        assert_eq!(clock.digit(5), (7, 6, Some(0.0)));
        for index in 0..5 {
            assert_eq!(clock.digit(index).2, None, "第 {index} 位不该翻");
        }
    }

    #[test]
    fn carry_staggers_the_chain() {
        let start = Instant::now();
        let mut clock = FlipClock::new(at(12, 34, 59));
        assert!(clock.set_time(at(12, 35, 0), start));
        let flipping = (0..6).filter(|i| clock.digit(*i).2.is_some()).count();
        assert_eq!(flipping, 3, "秒十、秒个、分个 三位都要翻");
        // 秒个位立刻起翻，其余两位先排队停在旧值上
        clock.advance(start + ms(10));
        assert!(clock.digit(5).2.unwrap() > 0.0);
        assert_eq!(clock.digit(4), (0, 5, Some(0.0)));
        assert_eq!(clock.digit(3), (5, 4, Some(0.0)));

        let stagger = Duration::from_millis(u64::from(carry_stagger(FLIP_MS)));
        clock.advance(start + stagger / 2);
        assert_eq!(clock.digit(4).2.unwrap(), 0.0, "秒十位还没轮到");
        clock.advance(start + stagger + stagger / 2);
        assert!(clock.digit(4).2.unwrap() > 0.0, "秒十位起翻");
        assert_eq!(clock.digit(3).2.unwrap(), 0.0, "分个位还没轮到");
    }

    /// 排队中的位显示的是旧值，进度停在零，绘制层据此画出完整的旧数字。
    #[test]
    fn queued_digit_still_reads_as_old_value() {
        let start = Instant::now();
        let mut clock = FlipClock::new(at(12, 34, 59));
        clock.set_time(at(12, 35, 0), start);
        clock.advance(start);
        assert_eq!(clock.digit(4), (0, 5, Some(0.0)));
    }

    #[test]
    fn flip_settles_after_duration() {
        let start = Instant::now();
        let mut clock = FlipClock::new(at(12, 34, 56));
        clock.set_time(at(12, 34, 57), start);
        assert!(clock.advance(start + ms(100)), "100ms 时仍在翻");
        let progress = clock.digit(5).2.unwrap();
        assert!(
            (progress - 1.0 / 3.0).abs() < 1e-3,
            "300ms 时长走到 100ms 应是三分之一"
        );
        assert!(!clock.advance(start + ms(300)), "到时长这一帧收敛");
        assert!(!clock.is_animating());
        assert_eq!(clock.digit(5), (7, 7, None));
    }

    #[test]
    fn custom_duration_controls_flip_length() {
        let start = Instant::now();
        let mut clock = FlipClock::with_duration(at(12, 34, 56), 100);
        clock.set_time(at(12, 34, 57), start);
        assert!(clock.advance(start + ms(60)), "60ms 时仍在翻");
        assert!(!clock.advance(start + ms(120)), "120ms 已超过 100ms 时长");
        assert!(!clock.is_animating());
        assert_eq!(clock.digit(5), (7, 7, None));
    }

    /// 进度只看墙钟，不看来了几帧：一帧跨过整个时长就直接收敛。
    #[test]
    fn progress_ignores_frame_cadence() {
        let start = Instant::now();
        let mut clock = FlipClock::new(at(12, 34, 56));
        clock.set_time(at(12, 34, 57), start);
        assert!(!clock.advance(start + ms(900)), "一帧跨过时长即翻完");
        assert_eq!(clock.digit(5), (7, 7, None));
    }

    #[test]
    fn restarting_a_flip_uses_the_value_on_screen() {
        let start = Instant::now();
        let mut clock = FlipClock::new(at(12, 34, 56));
        clock.set_time(at(12, 34, 57), start);
        // 翻到一半又来新值：旧值取「此刻已经显示的那个」，否则画面会闪回 6
        clock.set_time(at(12, 34, 58), start + ms(120));
        assert_eq!(clock.digit(5), (8, 7, Some(0.0)));
    }

    /// 掉拍时（56 → 58）跨了一位以上，直接落定，不演两连翻。
    #[test]
    fn skipped_tick_lands_without_flip() {
        let now = Instant::now();
        let mut clock = FlipClock::new(at(12, 34, 56));
        assert!(clock.set_time(at(12, 34, 58), now));
        assert!(!clock.is_animating());
        assert_eq!(clock.digit(5), (8, 8, None));
    }

    /// 跨分钟、跨天的正常进位仍要翻页，只有「不止一秒」才算掉拍。
    #[test]
    fn day_rollover_still_flips() {
        let now = Instant::now();
        let mut clock = FlipClock::new(Clock {
            year: 2024,
            month: 1,
            day: 31,
            hour: 23,
            minute: 59,
            second: 59,
            ..Clock::default()
        });
        let next = Clock {
            year: 2024,
            month: 2,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
            ..Clock::default()
        };
        assert!(clock.set_time(next, now));
        assert!(clock.is_animating());
    }
}