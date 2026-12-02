/// Track physical button transitions, not every DOWN notification. Injected
/// events still follow the input policy but must not replay physical feedback.
#[derive(Default)]
pub struct Feedback {
    buttons: [bool; 3],
}

impl Feedback {
    pub fn event(&mut self, button: usize, down: bool, injected: bool) -> bool {
        if injected {
            return false;
        }
        let tap = down && !self.buttons[button];
        self.buttons[button] = down;
        tap
    }

    pub fn held(&self) -> bool {
        self.buttons.iter().any(|&button| button)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_right_down_only_taps_once() {
        let mut feedback = Feedback::default();
        assert!(feedback.event(1, true, false));
        assert!(!feedback.event(1, true, false));
        assert!(!feedback.event(1, false, false));
        assert!(!feedback.held());
    }

    #[test]
    fn synthetic_replay_does_not_tap_or_release_physical_press() {
        let mut feedback = Feedback::default();
        assert!(feedback.event(1, true, false));
        assert!(!feedback.event(1, false, true));
        assert!(feedback.held());
        assert!(!feedback.event(1, true, true));
        assert!(!feedback.event(1, false, false));
    }

    #[test]
    fn real_double_click_is_preserved() {
        let mut feedback = Feedback::default();
        assert!(feedback.event(1, true, false));
        assert!(!feedback.event(1, false, false));
        assert!(feedback.event(1, true, false));
        assert!(!feedback.event(1, false, false));
    }
}
