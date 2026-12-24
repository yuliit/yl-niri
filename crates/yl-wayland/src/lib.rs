//! yl-wayland —— yl-niri-shell 的 Wayland 基础层。
//!
//! 这一层把「连接合成器、拿全局对象、建 layer-shell 表面、上传共享内存位图、
//! 收输入事件」这些样板代码收拢到一个 [`App`] 里，让 `yl-bar` / `yl-notify` /
//! `yl-panel` / `yl-term` / `yl-lock` 只关心「画什么」和「点了什么」。
//!
//! - [`types`] 是与协议细节无关的抽象（层级、锚点、事件），上层组件的布局与
//!   事件处理可以完全单测；
//! - [`App`] 是真实的 Wayland 客户端，实现放在私有的 `linux` 模块里。

pub mod types;

pub use types::{
    Anchors, CursorRect, Error, Event, InputEvent, Keyboard, Layer,
    LayerOptions, Margin, OutputInfo, PointerButton, ResizeEdges, SurfaceId,
    TextInputEvent, WindowOptions, WorkspaceInfo,
};

mod linux;

pub use linux::App;

/// 由预乘 ARGB8888 缓冲推算所需字节数，避免上层算错导致越界。
pub fn argb_len(width: u32, height: u32) -> usize {
    width as usize * height as usize * 4
}

/// 校验一块像素缓冲是否够大，不够时给出明确错误而不是 panic。
pub fn check_argb(width: u32, height: u32, pixels: &[u8]) -> Result<(), Error> {
    let need = argb_len(width, height);
    if pixels.len() < need {
        return Err(Error::Io(format!(
            "像素缓冲不足：需要 {need} 字节，实际 {}",
            pixels.len()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argb_len_matches_stride() {
        assert_eq!(argb_len(10, 10), 400);
        assert_eq!(argb_len(0, 10), 0);
    }

    #[test]
    fn check_argb_rejects_short_buffers() {
        assert!(check_argb(4, 4, &[0u8; 64]).is_ok());
        let error = check_argb(4, 4, &[0u8; 32]).unwrap_err();
        assert!(error.to_string().contains("像素缓冲不足"));
    }
}
