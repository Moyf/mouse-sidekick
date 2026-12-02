/// Fail open: cursor hiding requires every prerequisite to be proven.
pub fn can_hide(
    requested: bool,
    active: bool,
    suspended: bool,
    frame_visible: bool,
    window_visible: bool,
    topmost: bool,
    interaction: bool,
) -> bool {
    requested && active && !suspended && frame_visible && window_visible && topmost && !interaction
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_hide_without_a_visible_pointer() {
        assert!(can_hide(true, true, false, true, true, true, false));
        assert!(!can_hide(true, true, true, true, true, true, false));
        assert!(!can_hide(true, true, false, false, true, true, false));
        assert!(!can_hide(true, true, false, true, false, true, false));
        assert!(!can_hide(true, true, false, true, true, false, false));
        assert!(!can_hide(true, false, false, true, true, true, false));
    }
}
