//! A rolling two-line window on a single native layer. No image transfers.
use g2::{Layer, Page, Rect};

const WIDTH: usize = 500;

fn advance(c: char) -> usize {
    match c {
        'i' | 'l' | 'I' | '!' | '.' | ':' | ',' | ';' | '\'' | '|' => 7,
        ' ' | 'r' | 'f' | 't' | 'j' | '(' | ')' | '-' | '/' | '"' => 10,
        'W' | 'M' | 'w' | 'm' | '@' => 24,
        'A'..='Z' => 19,
        c if c.is_ascii() => 15,
        _ => 28,
    }
}

#[derive(Default)]
pub struct Captions {
    raw: String,
    shown: String,
}

impl Captions {
    /// The guide defines transcript events as append-only pieces. Keep a tail
    /// of recently displayed text and never assume a piece is a complete word.
    pub fn push(&mut self, delta: &str) -> Option<String> {
        if delta.is_empty() {
            return None;
        }
        for c in delta.chars() {
            if c.is_whitespace() {
                if !self.raw.ends_with(' ') {
                    self.raw.push(' ');
                }
            } else if !c.is_control() {
                self.raw.push(c);
            }
        }
        if self.raw.len() > 4096 {
            // Drop past lines at an existing wrap point so the two visible
            // lines do not jump when the history window is compacted.
            self.raw =
                wrap(&self.raw).replace('\n', " ") + if self.raw.ends_with(' ') { " " } else { "" };
        }
        let next = wrap(&self.raw);
        if next.is_empty() || next == self.shown {
            return None;
        }
        self.shown.clone_from(&next);
        Some(next)
    }
}

fn wrap(text: &str) -> String {
    let mut previous = String::new();
    let mut current = String::new();
    let mut used = 0;
    for word in text.split_whitespace() {
        let width: usize = word.chars().map(advance).sum();
        if used > 0 && used + advance(' ') + width > WIDTH {
            previous = std::mem::take(&mut current);
            used = 0;
        }
        if used != 0 {
            current.push(' ');
            used += advance(' ');
        }
        for c in word.chars() {
            if used + advance(c) > WIDTH {
                previous = std::mem::take(&mut current);
                used = 0;
            }
            current.push(c);
            used += advance(c);
        }
    }
    if previous.is_empty() {
        current
    } else {
        format!("{previous}\n{current}")
    }
}

pub fn page(text: &str) -> Page {
    Page {
        layers: vec![Layer::text(801, Rect::new(20, 190, 536, 90), text)],
        focus: Some(801),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pieces_remain_words_and_silence_never_clears() {
        let mut caps = Captions::default();
        assert!(caps.push(" \n").is_none());
        assert_eq!(caps.push("To").unwrap(), "To");
        assert_eq!(caps.push("day").unwrap(), "Today");
        assert_eq!(caps.push("  we\r\nleave.").unwrap(), "Today we leave.");
        assert!(caps.push("  ").is_none());
        assert!(caps.push("").is_none());
    }
    #[test]
    fn long_stream_stays_on_two_lines_and_can_patch_in_place() {
        let mut caps = Captions::default();
        for _ in 0..120 {
            let s = caps
                .push(" This is a continuous stream of translated words. ")
                .unwrap_or_else(|| caps.shown.clone());
            assert!(s.lines().count() <= 2);
            assert!(
                s.lines()
                    .all(|l| l.chars().map(advance).sum::<usize>() <= WIDTH)
            );
            assert!(s.ends_with("translated words.") || s.ends_with("words."));
        }
        let tail = caps.push(&"東".repeat(125)).unwrap();
        assert!(tail.lines().count() <= 2 && tail.ends_with('東'));
        let first = page("Hello");
        let second = page(&tail);
        second.validate().unwrap();
        assert_eq!(second.changed_text(&first).unwrap().len(), 1);
    }
}
