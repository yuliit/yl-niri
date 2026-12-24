//! 输入法接线：把合成器转发的 `zwp_text_input_v3` 事件落到 [`Field`] 上。
//!
//! 组件侧只剩两件事：
//!
//! 1. 每帧算一次光标矩形（[`Field::caret_rect`]），交给 [`TextBinding::bind`]，
//!    由它负责 enable / 挪光标 / disable；
//! 2. 收到 [`TextInputEvent`] 时调 [`apply`]，把预编辑、上屏、删除写进输入框。
//!
//! 这样每个带输入框的组件都不必自己判「什么时候该向合成器申请文本输入」，
//! 也不会漏掉「输入框收起来要解绑」这一步——不解绑的话，输入法会以为用户
//! 还在打字，候选窗一直挂在屏幕上。

use yl_ui::field::Field;
use yl_ui::Rect;
use yl_wayland::{App, CursorRect, SurfaceId, TextInputEvent};

/// 一次输入法事件对输入框造成的影响。
///
/// 只改预编辑不算文本变化：结果列表、过滤条件都不该跟着重算，否则拼写的
/// 每一个按键都会把选中项弹回第一行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// 输入框没有变化。
    None,
    /// 只改了预编辑：要重绘，但正文没动。
    Preedit,
    /// 正文变了：列表、过滤结果都要跟着重算。
    Text,
}

/// 把输入法下发的一批结果写进输入框。
pub fn apply(field: &mut Field, event: &TextInputEvent) -> Change {
    match event {
        TextInputEvent::Preedit { text, cursor } => {
            match field.set_preedit(text, *cursor) {
                true => Change::Preedit,
                false => Change::None,
            }
        }
        TextInputEvent::Commit { text } => match field.commit(text) {
            true => Change::Text,
            false => Change::None,
        },
        TextInputEvent::Delete { before, after } => {
            match field.delete_surrounding(*before, *after) {
                true => Change::Text,
                false => Change::None,
            }
        }
    }
}

/// 光标矩形转成合成器要的整数格式。
pub fn cursor_rect(rect: Rect) -> CursorRect {
    CursorRect::new(rect.x, rect.y, rect.w, rect.h)
}

/// 一个表面与输入法的绑定状态。
///
/// 组件主循环里存一份，每帧调一次 [`TextBinding::bind`]；表面销毁或输入框
/// 收起时 [`bind`](TextBinding::bind) 收到 `None` 会自己解绑。
#[derive(Debug, Default)]
pub struct TextBinding {
    /// 已经向合成器申请过文本输入的表面。
    surface: Option<SurfaceId>,
    /// 上一次上报的光标矩形，用来判断光标是否挪了位置。
    cursor: Option<CursorRect>,
}

impl TextBinding {
    /// 让文本输入跟随「当前有没有在编辑」。
    ///
    /// 只在状态真正变化时发请求：`enable` 之后每帧重复发一次会让合成器反复
    /// 重置输入法状态，正在拼写的字会被打断。光标挪位单独走
    /// `set_cursor_rectangle`，代价很小。
    pub fn bind(
        &mut self,
        app: &mut App,
        surface: SurfaceId,
        cursor: Option<CursorRect>,
    ) {
        match (cursor, self.surface) {
            (Some(cursor), None) => {
                if app.enable_text_input(surface, cursor) {
                    self.surface = Some(surface);
                    self.cursor = Some(cursor);
                }
            }
            (Some(cursor), Some(_)) => {
                if self.cursor != Some(cursor) {
                    app.set_text_cursor(surface, cursor);
                    self.cursor = Some(cursor);
                }
            }
            (None, Some(_)) => {
                app.disable_text_input(surface);
                self.surface = None;
                self.cursor = None;
            }
            (None, None) => {}
        }
    }

    /// 表面被销毁时调用：解绑但不发请求（合成器那边已经跟着表面一起没了）。
    pub fn forget(&mut self) {
        self.surface = None;
        self.cursor = None;
    }
}
