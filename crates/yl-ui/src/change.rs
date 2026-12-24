//! 输入状态的变更追踪。
//!
//! 组件的 `set_hover` / `set_press` 都要回答同一个问题：这次输入有没有真的改变状态，
//! 只有变了才需要重画。

/// 值真的变了才写入并返回 `true`。
pub fn set_if_changed<T: PartialEq>(slot: &mut T, next: T) -> bool {
    if *slot == next {
        return false;
    }
    *slot = next;
    true
}

#[cfg(test)]
mod tests {
    use super::set_if_changed;

    #[test]
    fn reports_only_real_changes() {
        let mut hover = Some(2usize);
        assert!(!set_if_changed(&mut hover, Some(2)), "同一格不该算变化");
        assert!(set_if_changed(&mut hover, Some(3)));
        assert_eq!(hover, Some(3));
        assert!(set_if_changed(&mut hover, None));
        assert_eq!(hover, None);
        assert!(!set_if_changed(&mut hover, None));
    }
}
