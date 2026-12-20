//! 离屏图层缓存。
//!
//! 把「不随动画变化」的内容（底板、卡片、静态文字）光栅化一次存成像素层，
//! 动画期间每帧只做一次带偏移的合成；列表滚动时复用同一层做位移拷贝。
//!
//! 内存纪律：每个图层都记录自己的像素数，[`LayerCache`] 持有总预算，
//! 超出时按最久未用淘汰，绝不让缓存无限增长。

use std::collections::HashMap;

use crate::geom::Rect;
use crate::paint::{Canvas, Color};

/// 单层缓存。
pub struct Layer {
    canvas: Canvas,
    valid: bool,
}

impl Layer {
    /// 新建全透明图层。
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            canvas: Canvas::new(width, height),
            valid: false,
        }
    }

    pub fn width(&self) -> u32 {
        self.canvas.width()
    }

    pub fn height(&self) -> u32 {
        self.canvas.height()
    }

    pub fn size(&self) -> (u32, u32) {
        (self.canvas.width(), self.canvas.height())
    }

    /// 内容是否已经画过、可以直接复用。
    pub fn is_valid(&self) -> bool {
        self.valid
    }

    /// 内容作废，下次需要重画。
    pub fn invalidate(&mut self) {
        self.valid = false;
    }

    /// 取得可写的画布；取用即视为「要重画」，返回后需要显式 [`Layer::finish`]。
    pub fn begin(&mut self) -> &mut Canvas {
        self.valid = false;
        self.canvas.clear(Color::TRANSPARENT);
        &mut self.canvas
    }

    /// 标记内容已经画完，可以复用。
    pub fn finish(&mut self) {
        self.valid = true;
    }

    /// 尺寸变了就重建缓冲，旧内容一并作废。
    pub fn resize(&mut self, width: u32, height: u32) {
        if self.canvas.width() != width || self.canvas.height() != height {
            self.canvas = Canvas::new(width, height);
            self.valid = false;
        }
    }

    /// 把本层按整数偏移合成到目标画布。
    pub fn blit(&self, target: &mut Canvas, dx: i32, dy: i32) {
        target.draw_layer(&self.canvas, dx, dy);
    }

    /// 合成后本层在目标画布上覆盖的区域（用于脏区估算与命中测试）。
    pub fn placement(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(
            dx as f32,
            dy as f32,
            self.canvas.width() as f32,
            self.canvas.height() as f32,
        )
    }

    /// 估算常驻内存（字节）。
    pub fn bytes(&self) -> usize {
        self.canvas.width() as usize * self.canvas.height() as usize * 4
    }
}

/// 带预算的图层表。
///
/// 键由调用方决定（例如 `("launcher", "grid")`）。超出预算时淘汰最久未用的层，
/// 保证内存上限可控。
pub struct LayerCache {
    layers: HashMap<String, Layer>,
    order: Vec<String>,
    budget_bytes: usize,
}

impl LayerCache {
    /// `budget_bytes` 是全部图层的像素总和上限，0 表示不缓存。
    pub fn new(budget_bytes: usize) -> Self {
        Self {
            layers: HashMap::new(),
            order: Vec::new(),
            budget_bytes,
        }
    }

    pub fn budget(&self) -> usize {
        self.budget_bytes
    }

    /// 当前所有层的常驻字节数。
    pub fn bytes(&self) -> usize {
        self.layers.values().map(Layer::bytes).sum()
    }

    pub fn len(&self) -> usize {
        self.layers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    /// 预算为 0 时不缓存，直接返回 `None`，调用方退回每帧直画。
    pub fn enabled(&self) -> bool {
        self.budget_bytes > 0
    }

    /// 取一层用于绘制；尺寸不符会自动重建。返回 `None` 表示当前不缓存。
    pub fn begin(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
    ) -> Option<&mut Canvas> {
        if !self.enabled() {
            return None;
        }
        let bytes = width as usize * height as usize * 4;
        self.reserve(key, bytes);
        let layer = self
            .layers
            .entry(key.to_string())
            .or_insert_with(|| Layer::new(width, height));
        layer.resize(width, height);
        Some(layer.begin())
    }

    /// 标记该层内容已画完。
    pub fn finish(&mut self, key: &str) {
        if let Some(layer) = self.layers.get_mut(key) {
            layer.finish();
        }
    }

    /// 该层是否可直接复用（尺寸一致且内容有效）。
    pub fn is_ready(&mut self, key: &str, width: u32, height: u32) -> bool {
        if !self.enabled() {
            return false;
        }
        match self.layers.get(key) {
            Some(layer) => layer.size() == (width, height) && layer.is_valid(),
            None => false,
        }
    }

    /// 把该层合成到目标画布；不存在时返回 `false`。
    pub fn blit(
        &mut self,
        key: &str,
        target: &mut Canvas,
        dx: i32,
        dy: i32,
    ) -> bool {
        match self.layers.get(key) {
            Some(layer) if layer.is_valid() => {
                layer.blit(target, dx, dy);
                true
            }
            _ => false,
        }
    }

    /// 让某个键失效（内容变了）。
    pub fn invalidate(&mut self, key: &str) {
        if let Some(layer) = self.layers.get_mut(key) {
            layer.invalidate();
        }
    }

    /// 清空全部缓存，释放内存。
    pub fn clear(&mut self) {
        self.layers.clear();
        self.order.clear();
    }

    /// 把 `key` 提到最新，并按「含本次将要占用的字节」淘汰最久未用的其他层。
    ///
    /// 必须在插入新层之前算账，否则新层还没进表，预算判定会漏掉它。
    fn reserve(&mut self, key: &str, bytes: usize) {
        if let Some(index) = self.order.iter().position(|k| k == key) {
            self.order.remove(index);
        }
        self.order.push(key.to_string());

        let mut total: usize = self
            .layers
            .iter()
            .filter(|(name, _)| name.as_str() != key)
            .map(|(_, layer)| layer.bytes())
            .sum();
        total += bytes;

        while total > self.budget_bytes {
            let victim =
                self.order.iter().find(|name| name.as_str() != key).cloned();
            let Some(victim) = victim else {
                return;
            };
            self.order.retain(|name| name != &victim);
            if let Some(layer) = self.layers.remove(&victim) {
                total -= layer.bytes();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(layer: &mut Layer, color: Color) {
        layer.begin().clear(color);
        layer.finish();
    }

    #[test]
    fn layer_reuses_content_after_finish() {
        let mut layer = Layer::new(8, 8);
        assert!(!layer.is_valid());
        layer.begin().clear(Color::WHITE);
        layer.finish();
        assert!(layer.is_valid());

        layer.invalidate();
        assert!(!layer.is_valid());
    }

    #[test]
    fn blit_copies_pixels_at_offset() {
        let mut layer = Layer::new(4, 4);
        fill(&mut layer, Color::rgb(200, 100, 50));

        let mut target = Canvas::new(16, 16);
        layer.blit(&mut target, 3, 5);
        assert_eq!(target.pixel(3, 5), [200, 100, 50, 255]);
        assert_eq!(target.pixel(6, 8), [200, 100, 50, 255]);
        assert_eq!(target.pixel(2, 5)[3], 0, "图层左侧不应被涂到");
        assert_eq!(target.pixel(7, 5)[3], 0, "图层右侧不应被涂到");
    }

    #[test]
    fn blit_marks_only_touched_region() {
        let mut layer = Layer::new(4, 4);
        fill(&mut layer, Color::WHITE);

        let mut target = Canvas::new(64, 64);
        layer.blit(&mut target, 10, 20);
        assert_eq!(
            target.damage().unwrap(),
            Rect::new(10.0, 20.0, 4.0, 4.0),
            "脏区应只是图层落点，不是整屏"
        );
    }

    #[test]
    fn blit_is_clipped_by_target_clip() {
        let mut layer = Layer::new(8, 8);
        fill(&mut layer, Color::WHITE);

        let mut target = Canvas::new(32, 32);
        target.set_clip(Some(Rect::new(0.0, 0.0, 4.0, 4.0)));
        layer.blit(&mut target, 0, 0);
        assert_eq!(target.pixel(0, 0)[3], 255);
        assert_eq!(target.pixel(5, 5)[3], 0, "裁剪外的像素不应被涂到");
    }

    #[test]
    fn resize_rebuilds_and_invalidates() {
        let mut layer = Layer::new(4, 4);
        fill(&mut layer, Color::WHITE);
        assert!(layer.is_valid());
        layer.resize(8, 8);
        assert_eq!(layer.size(), (8, 8));
        assert!(!layer.is_valid(), "重建后旧内容应作废");
        assert_eq!(layer.bytes(), 8 * 8 * 4);
    }

    #[test]
    fn resize_to_same_size_keeps_content() {
        let mut layer = Layer::new(4, 4);
        fill(&mut layer, Color::WHITE);
        layer.resize(4, 4);
        assert!(layer.is_valid(), "尺寸没变不该作废");
    }

    #[test]
    fn cache_disabled_with_zero_budget() {
        let mut cache = LayerCache::new(0);
        assert!(!cache.enabled());
        assert!(cache.begin("a", 8, 8).is_none());
        assert!(!cache.is_ready("a", 8, 8));
        assert!(cache.is_empty());
    }

    #[test]
    fn cache_roundtrip_reuses_layer() {
        let mut cache = LayerCache::new(1 << 20);
        let canvas = cache.begin("panel", 16, 16).expect("预算够就该缓存");
        canvas.clear(Color::WHITE);
        cache.finish("panel");
        assert!(cache.is_ready("panel", 16, 16));
        assert!(!cache.is_ready("panel", 32, 16), "尺寸不符不能复用");

        let mut target = Canvas::new(32, 32);
        assert!(cache.blit("panel", &mut target, 4, 4));
        assert_eq!(target.pixel(4, 4), [255, 255, 255, 255]);
        assert!(!cache.blit("missing", &mut target, 0, 0));
    }

    #[test]
    fn cache_size_mismatch_rebuilds_buffer() {
        let mut cache = LayerCache::new(1 << 20);
        cache.begin("panel", 16, 16).unwrap().clear(Color::WHITE);
        cache.finish("panel");
        cache.begin("panel", 32, 32).unwrap().clear(Color::BLACK);
        cache.finish("panel");
        assert!(cache.is_ready("panel", 32, 32));
    }

    #[test]
    fn cache_evicts_when_over_budget() {
        // 两层 64×64 共 32 KB，预算只够一层。
        let mut cache = LayerCache::new(64 * 64 * 4);
        cache.begin("a", 64, 64).unwrap().clear(Color::WHITE);
        cache.finish("a");
        cache.begin("b", 64, 64).unwrap().clear(Color::WHITE);
        cache.finish("b");
        assert_eq!(cache.len(), 1, "超预算应淘汰最久未用的层");
        assert!(cache.bytes() <= cache.budget());
        assert!(!cache.is_ready("a", 64, 64));
        assert!(cache.is_ready("b", 64, 64));
    }

    #[test]
    fn cache_touch_protects_recently_used_layer() {
        let mut cache = LayerCache::new(64 * 64 * 4 * 2);
        cache.begin("a", 64, 64).unwrap().clear(Color::WHITE);
        cache.finish("a");
        cache.begin("b", 64, 64).unwrap().clear(Color::WHITE);
        cache.finish("b");

        cache.begin("a", 64, 64).unwrap().clear(Color::WHITE);
        cache.finish("a");
        assert_eq!(cache.len(), 2, "预算够两层时不该淘汰");

        cache.begin("c", 64, 64).unwrap().clear(Color::WHITE);
        cache.finish("c");
        assert_eq!(cache.len(), 2);
        assert!(cache.is_ready("a", 64, 64), "刚用过的 a 应留下");
        assert!(!cache.is_ready("b", 64, 64), "最久未用的 b 应被淘汰");
    }

    #[test]
    fn cache_clear_releases_memory() {
        let mut cache = LayerCache::new(1 << 20);
        cache.begin("a", 16, 16).unwrap();
        cache.finish("a");
        assert!(cache.bytes() > 0);
        cache.clear();
        assert_eq!(cache.bytes(), 0);
        assert!(cache.is_empty());
    }
}
