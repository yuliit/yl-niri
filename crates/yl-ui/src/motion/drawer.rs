//! 抽屉式进出场。
//!
//! 展开与收起共用同一条进度弹簧，只是目标不同；`is_gone` 为真时内容已整块退
//! 到表面之外，组件可以把表面连同画布一起销毁。

use std::time::Instant;

use super::{spatial_token, MotionSpec, Speed, Spring};

/// 抽屉式进出场：整块内容沿垂直方向滑进滑出，不缩放、不淡入。
///
/// 一条 `0 → 1` 的进度弹簧驱动 `位移 = 行程 × (1 − 进度)`，收起时整块退到
/// 表面之外被裁掉，展开时从边缘滑进来。观感是抽屉被拉开 / 推回去，而不是
/// 原地缩放淡入。
///
/// 弹簧取 [`spatial_token`] 的 `Speed::Default`：Expressive 方案的默认空间
/// 弹簧是 `[380, 2 × 0.8 × √380]`，Standard 方案是 `[700, 2 × 0.9 × √700]`。
/// 手感不用另调，跟着 `[motion]` 的 `scheme` 走。
///
/// 只有一条弹簧：位移是唯一的动画属性，没有透明度或缩放需要另配一条
/// 「效果」弹簧。`reduce_motion` 打开时整段动画退化成硬切，收起即刻结束。
#[derive(Clone, Copy, Debug)]
pub struct DrawerTransition {
    /// `0` 完全收起、`1` 完全展开。
    progress: Spring,
    spec: MotionSpec,
    open: bool,
    /// 是否展开过。区分「刚建出来、还没呼出过」与「正在退场」：两者的
    /// `open` 都是 `false`，但只有后者才该被当成「正在收起」。
    shown: bool,
    /// 上一帧时间；`None` 表示还没同步过，首帧不推进。
    last: Option<Instant>,
}

impl DrawerTransition {
    /// 建一个收起的抽屉：进度 `0`，展开要显式 [`DrawerTransition::open`]。
    pub fn new(spec: MotionSpec) -> Self {
        let spatial = spatial_token(spec.scheme, Speed::Default);
        Self {
            progress: Spring::settled(spatial.stiffness, spatial.damping, 0.0),
            spec,
            open: false,
            shown: false,
            last: None,
        }
    }

    /// 拉开抽屉。
    ///
    /// 已经展开时什么都不做：换视图不该重放一遍进场，只有真正从收起态呼出
    /// 才有。退场演到一半被叫回来时，弹簧从当前位置和当前速度接着推，屏幕上
    /// 看到的是原路折返，而不是先跳回收起态再重新滑出来。
    pub fn open(&mut self) {
        if self.open {
            return;
        }
        self.open = true;
        self.shown = true;
        self.retarget(1.0);
    }

    /// 推回抽屉。收到底不等于表面可以销毁，[`DrawerTransition::is_gone`]
    /// 才是那个信号：退场期间必须继续提交帧，否则抽屉会在半路上被整块抹掉。
    pub fn close(&mut self) {
        if !self.open {
            return;
        }
        self.open = false;
        self.retarget(0.0);
    }

    /// 换目标值；时间戳的处理集中在这一处。
    fn retarget(&mut self, target: f32) {
        // 弹簧还在跑时沿用上一帧时间戳，折返这一帧才接得上；停稳后重新
        // 起算，免得把「闲置了很久」的那段时间当成一帧吃掉。
        if !self.is_animating() {
            self.last = None;
        }
        if !self.spec.animated {
            self.progress.snap_to(target);
            return;
        }
        self.progress.set_target(target);
    }

    /// 立刻落到当前目标，用于首帧布局与动效关闭。
    ///
    /// 默认展开的抽屉如果建出来再 [`DrawerTransition::open`]，首帧会从收起态
    /// 滑一遍，等于窗口刚出现时整块内容再演一次进场。首帧直接落位更干净。
    pub fn settle(&mut self) {
        let target = if self.open { 1.0 } else { 0.0 };
        self.progress.snap_to(target);
        self.last = None;
    }

    /// 当前进度，`0` 收起、`1` 展开。
    pub fn progress(&self) -> f32 {
        self.progress.value()
    }

    /// 这一帧要把整块内容沿 y 轴平移多少像素（负值向上）。
    ///
    /// `travel` 是行程，取表面高度即可：收起时整块刚好退到表面上边界之外，
    /// 一个像素都不剩，于是被表面自然裁掉。进度夹在 `[0, 1]` 内——弹簧的
    /// 那点回弹不该让面板越过终态，露出一条本不该有的缝。
    pub fn offset(&self, travel: f32) -> f32 {
        let progress = self.progress.value().clamp(0.0, 1.0);
        -(1.0 - progress) * travel.max(0.0)
    }

    /// 正在展开。
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// 正在退场。还没呼出过的抽屉不算「正在退场」，它的 `open` 同样是
    /// `false`，但那是初始态，不是动画。
    pub fn is_closing(&self) -> bool {
        self.shown && !self.open
    }

    /// 还有动画要推进。
    pub fn is_animating(&self) -> bool {
        !self.progress.is_settled()
    }

    /// 退场已经跑完，表面可以销毁了。
    pub fn is_gone(&self) -> bool {
        self.is_closing() && !self.is_animating()
    }

    /// 推进一帧，返回是否还有动画在跑。
    pub fn sync(&mut self, now: Instant) -> bool {
        if !self.spec.animated {
            return false;
        }
        let dt = match self.last {
            Some(last) => now.saturating_duration_since(last).as_secs_f32(),
            None => 0.0,
        };
        self.last = Some(now);
        self.progress.step(dt);
        self.is_animating()
    }

    /// 屏幕上的指针坐标换回面板的逻辑坐标。
    ///
    /// 整块内容是「平移」下去的，逆变换就是把这段位移减回去。格子矩形与命中
    /// 逻辑一个像素都不用改，抽屉滑到一半点下去，仍落在看到的那一格上。
    /// 只在动画期间换算：停稳后位移本来就是 `0`，多算一次反而引入误差。
    pub fn local_point(&self, x: f32, y: f32, travel: f32) -> (f32, f32) {
        if !self.is_animating() {
            return (x, y);
        }
        (x, y - self.offset(travel))
    }
}
