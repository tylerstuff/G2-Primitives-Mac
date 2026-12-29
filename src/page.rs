//! Native containers. Layout changes and content-only updates have different costs.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

pub const WIDTH: u32 = 576;
pub const HEIGHT: u32 = 288;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}
impl Rect {
    pub const FULL: Self = Self {
        x: 0,
        y: 0,
        width: WIDTH,
        height: HEIGHT,
    };
    pub fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
    fn validate(self) -> Result<()> {
        ensure!(
            (1..=WIDTH).contains(&self.width)
                && (1..=HEIGHT).contains(&self.height)
                && self.x <= WIDTH - self.width
                && self.y <= HEIGHT - self.height,
            "The layer must fit within 576 × 288."
        );
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", tag = "kind", deny_unknown_fields)]
pub enum Body {
    Text { text: String },
    List { items: Vec<String> },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    pub id: u32,
    pub rect: Rect,
    pub body: Body,
    #[serde(default)]
    pub border: u8,
    #[serde(default = "default_intensity")]
    pub border_color: u8,
    #[serde(default)]
    pub border_radius: u8,
    #[serde(default)]
    pub padding: u8,
}

fn default_intensity() -> u8 {
    15
}

impl Layer {
    pub fn text(id: u32, rect: Rect, text: impl Into<String>) -> Self {
        Self {
            id,
            rect,
            body: Body::Text { text: text.into() },
            border: 0,
            border_color: default_intensity(),
            border_radius: 0,
            padding: 0,
        }
    }
    pub fn list(id: u32, rect: Rect, items: Vec<String>) -> Self {
        Self {
            id,
            rect,
            body: Body::List { items },
            border: 0,
            border_color: default_intensity(),
            border_radius: 0,
            padding: 0,
        }
    }
    pub(crate) fn name(&self) -> String {
        format!("g{}", self.id)
    }
    pub(crate) fn item_width(&self) -> u32 {
        self.rect
            .width
            .saturating_sub(2 * (u32::from(self.padding) + u32::from(self.border)))
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(self.id > 0, "Layer IDs start at 1.");
        self.rect.validate()?;
        ensure!(
            self.border <= 5 && self.padding <= 32,
            "Use a 0–5 px border and 0–32 px padding."
        );
        ensure!(
            self.border_color <= 15 && self.border_radius <= 10,
            "Use 0–15 for border intensity and 0–10 px for the radius."
        );
        let inset = 2 * (u32::from(self.border) + u32::from(self.padding));
        ensure!(
            inset < self.rect.width.min(self.rect.height),
            "Border and padding leave no content area."
        );
        match &self.body {
            Body::Text { text } => ensure!(
                text.len() <= 999 && !text.contains('\0'),
                "Use at most 999 UTF-8 bytes of text without NUL characters."
            ),
            Body::List { items } => {
                ensure!((1..=20).contains(&items.len()), "A list has 1–20 rows.");
                for item in items {
                    ensure!(
                        !item.trim().is_empty()
                            && item.len() <= 63
                            && !item.contains(['\0', '\n', '\r']),
                        "Each list row needs 1–63 UTF-8 bytes on one line."
                    );
                }
            }
        }
        Ok(())
    }
    pub(crate) fn same_layout(&self, other: &Self) -> bool {
        self.id == other.id
            && self.rect == other.rect
            && self.border == other.border
            && self.border_color == other.border_color
            && self.border_radius == other.border_radius
            && self.padding == other.padding
            && match (&self.body, &other.body) {
                (Body::Text { .. }, Body::Text { .. }) => true,
                (a, b) => a == b,
            }
    }
}
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub layers: Vec<Layer>,
    #[serde(default)]
    pub focus: Option<u32>,
}
impl Page {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn focused(&self) -> Option<u32> {
        self.focus.or_else(|| self.layers.first().map(|l| l.id))
    }
    pub fn layer(&self, id: u32) -> Option<&Layer> {
        self.layers.iter().find(|l| l.id == id)
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.layers.len() <= 8,
            "Use at most eight text and list layers combined."
        );
        let mut lists = 0;
        for (i, l) in self.layers.iter().enumerate() {
            l.validate()?;
            ensure!(
                !self.layers[..i].iter().any(|x| x.id == l.id),
                "Duplicate layer ID {}.",
                l.id
            );
            if matches!(l.body, Body::List { .. }) {
                lists += 1;
            }
        }
        ensure!(lists <= 4, "Use at most four lists.");
        ensure!(
            self.focus.is_none_or(|id| self.layer(id).is_some()),
            "The input target must be an existing layer."
        );
        Ok(())
    }
    /// Insert a new layer or replace one atomically. Focus defaults to the first.
    pub fn put(&mut self, layer: Layer) -> Result<()> {
        let mut next = self.clone();
        if let Some(existing) = next.layers.iter_mut().find(|l| l.id == layer.id) {
            *existing = layer;
        } else {
            next.layers.push(layer);
        }
        next.validate()?;
        *self = next;
        Ok(())
    }
    pub fn remove(&mut self, id: u32) -> Result<()> {
        let idx = self
            .layers
            .iter()
            .position(|l| l.id == id)
            .context("Unknown layer.")?;
        self.layers.remove(idx);
        if self.focus == Some(id) {
            self.focus = None;
        }
        Ok(())
    }
    pub fn set_text(&mut self, id: u32, text: impl Into<String>) -> Result<()> {
        let mut layer = self.layer(id).context("Unknown layer.")?.clone();
        ensure!(
            matches!(layer.body, Body::Text { .. }),
            "Select a text layer."
        );
        layer.body = Body::Text { text: text.into() };
        self.put(layer)
    }
    /// None means rebuild. An empty vector means no Bluetooth display writes.
    pub fn changed_text(&self, previous: &Self) -> Option<Vec<&Layer>> {
        if self.focused() != previous.focused() || self.layers.len() != previous.layers.len() {
            return None;
        }
        let mut updates = Vec::new();
        for (a, b) in self.layers.iter().zip(&previous.layers) {
            if !a.same_layout(b) {
                return None;
            }
            if a.body != b.body {
                updates.push(a);
            }
        }
        Some(updates)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn content_writes_are_independent_of_layout() {
        let mut p = Page::new();
        p.put(Layer::text(1, Rect::new(0, 0, 200, 40), "a"))
            .unwrap();
        p.put(Layer::text(2, Rect::new(0, 40, 200, 40), "b"))
            .unwrap();
        let old = p.clone();
        assert!(p.changed_text(&old).unwrap().is_empty());
        p.set_text(2, "changed").unwrap();
        let changes = p.changed_text(&old).unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].id, 2);
        p.focus = Some(2);
        assert!(p.changed_text(&old).is_none());
        p.remove(2).unwrap();
        assert_eq!(p.focused(), Some(1));
    }
    #[test]
    fn bounds_and_utf8_are_validated_before_mutation() {
        let mut p = Page::new();
        for r in [
            Rect::new(u32::MAX, 0, 2, 2),
            Rect::new(0, 280, 10, 10),
            Rect::new(0, 0, 0, 1),
        ] {
            assert!(p.put(Layer::text(2, r, "bad")).is_err());
        }
        assert!(p.layers.is_empty());
        p.put(Layer::text(1, Rect::FULL, "good")).unwrap();
        assert!(p.set_text(1, "★".repeat(334)).is_err());
        assert_eq!(p.layers[0], Layer::text(1, Rect::FULL, "good"));
        assert!(
            p.put(Layer::list(2, Rect::FULL, vec!["x".into(); 21]))
                .is_err()
        );
    }
}
