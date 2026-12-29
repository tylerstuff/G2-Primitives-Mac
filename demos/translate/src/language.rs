//! A two-choice picker that stays in a single native text layer.
use g2::local::Control;
use std::time::{Duration, Instant};
#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub enum Language {
    #[default]
    English,
    Korean,
}
impl Language {
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "en" => Some(Self::English),
            "ko" => Some(Self::Korean),
            _ => None,
        }
    }
    pub fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Korean => "ko",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::Korean => "Korean",
        }
    }
    fn other(self) -> Self {
        match self {
            Self::English => Self::Korean,
            Self::Korean => Self::English,
        }
    }
    pub fn choices(self) -> &'static str {
        match self {
            Self::English => "> English\n   Korean",
            Self::Korean => "   English\n> Korean",
        }
    }
}

#[derive(Default)]
pub struct Picker {
    pub highlighted: Option<Language>,
    pub target: Language,
    deadline: Option<Instant>,
}

#[derive(Debug, PartialEq)]
pub enum Action {
    Nothing,
    Draw,
    Dismiss,
    Select(Language),
}

impl Picker {
    pub fn choose(&mut self, next: Language) -> Action {
        self.highlighted = None;
        self.deadline = None;
        if self.target == next {
            return Action::Dismiss;
        }
        self.target = next;
        Action::Select(next)
    }
    pub fn cancel(&mut self) -> Action {
        self.deadline = None;
        if self.highlighted.take().is_some() {
            Action::Dismiss
        } else {
            Action::Nothing
        }
    }
    pub fn tick(&mut self, now: Instant) -> Action {
        if self.deadline.is_some_and(|t| now >= t) {
            self.cancel()
        } else {
            Action::Nothing
        }
    }
    pub fn input(&mut self, button: Control, now: Instant) -> Action {
        self.highlighted = match (self.highlighted, button) {
            (None, Control::DoubleTap) => Some(self.target),
            (Some(_), Control::DoubleTap) => return self.cancel(),
            (Some(lang), Control::SwipeUp | Control::SwipeDown) => Some(lang.other()),
            (Some(lang), Control::Tap) => return self.choose(lang),
            _ => return Action::Nothing,
        };
        self.deadline = Some(now + Duration::from_secs(12));
        Action::Draw
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn either_swipe_then_tap_selects_both_ways() {
        use Control::*;
        let mut p = Picker::default();
        let now = Instant::now();
        assert_eq!(p.input(Tap, now), Action::Nothing);
        for (swipe, next) in [(SwipeDown, Language::Korean), (SwipeUp, Language::English)] {
            assert_eq!(p.input(DoubleTap, now), Action::Draw);
            assert_eq!(p.highlighted, Some(p.target));
            assert_eq!(p.input(swipe, now), Action::Draw);
            assert_ne!(p.target, next);
            assert!(
                p.highlighted
                    .unwrap()
                    .choices()
                    .contains(&format!("> {}", next.label()))
            );
            assert_eq!(p.input(Tap, now), Action::Select(next));
            assert_eq!(p.target, next);
            assert_eq!(p.highlighted, None);
        }
    }
    #[test]
    fn no_accidental_selections() {
        let mut p = Picker::default();
        let t = Instant::now();
        p.input(Control::DoubleTap, t);
        p.input(Control::SwipeUp, t);
        assert_eq!(p.input(Control::DoubleTap, t), Action::Dismiss);
        assert_eq!(p.target, Language::English);
        p.input(Control::DoubleTap, t);
        p.input(Control::SwipeUp, t);
        assert_eq!(p.tick(t + Duration::from_secs(13)), Action::Dismiss);
        assert_eq!(p.input(Control::Tap, t), Action::Nothing);
        assert_eq!(p.target, Language::English);
        assert_eq!(Language::from_code("es"), None);
    }
}
