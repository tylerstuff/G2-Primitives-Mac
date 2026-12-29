//! Export host parameters for an authorized mobile app. No mobile SDK or
//! license is loaded here. The firmware session remains the SDK's job.
use crate::{Body, Layer, Page};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};

impl Page {
    /// JSON parameters for Enterprise createPage or rebuildPage.
    /// The first layer is the back of the stack.
    pub fn enterprise_parameters(&self) -> Result<Value> {
        self.validate()?;
        ensure!(
            !self.layers.is_empty(),
            "Add a layer before exporting an Enterprise page."
        );
        let mut texts = Vec::new();
        let mut lists = Vec::new();
        for (i, l) in self.layers.iter().enumerate() {
            let mut layer = json!({
                "containerId": l.id, "containerName": l.name(),
                "xPosition": l.rect.x, "yPosition": l.rect.y,
                "width": l.rect.width, "height": l.rect.height,
                "borderWidth": l.border, "borderColor": l.border_color,
                "borderRadius": l.border_radius, "paddingLength": l.padding,
                "isEventCapture": self.focused() == Some(l.id), "zOrderIndex": i+1
            });
            match &l.body {
                Body::Text { text } => {
                    layer["content"] = json!(text);
                    texts.push(layer);
                }
                Body::List { items } => {
                    layer["itemContainer"] = json!({
                        "itemNames": items, "itemWidth": l.item_width(),
                        "isItemSelectBorderEnabled": true
                    });
                    lists.push(layer);
                }
            }
        }
        Ok(json!({"textObjects": texts, "listObjects": lists}))
    }
}
impl Layer {
    /// JSON parameters for Enterprise updateText on a previously exported layer.
    pub fn enterprise_text(&self) -> Result<Value> {
        self.validate()?;
        let Body::Text { text } = &self.body else {
            bail!("Select a text layer.")
        };
        Ok(json!({"containerId": self.id, "containerName": self.name(), "content": text}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Rect;

    #[test]
    fn preserves_capture_stacking_and_patch_identity() {
        let mut p = Page::new();
        assert!(p.enterprise_parameters().is_err());
        let mut list = Layer::list(
            9,
            Rect::new(20, 70, 320, 110),
            vec!["One".into(), "Two".into()],
        );
        list.border = 2;
        list.border_radius = 8;
        list.border_color = 6;
        list.padding = 8;
        assert!(list.enterprise_text().is_err());
        p.put(list).unwrap();
        p.put(Layer::text(4, Rect::new(20, 10, 250, 42), "A"))
            .unwrap();
        let params = p.enterprise_parameters().unwrap();
        let l = &params["listObjects"][0];
        let t = &params["textObjects"][0];
        assert_eq!(l["isEventCapture"], true);
        assert_eq!(l["itemContainer"]["itemWidth"], 300);
        assert_eq!(l["borderRadius"], 8);
        assert_eq!(l["borderColor"], 6);
        assert_eq!(l["zOrderIndex"], 1);
        assert_eq!(t["zOrderIndex"], 2);
        assert_eq!(t["isEventCapture"], false);
        p.set_text(4, "B").unwrap();
        let patch = p.layer(4).unwrap().enterprise_text().unwrap();
        assert_eq!(patch["containerName"], t["containerName"]);
        assert_eq!(patch["containerId"], t["containerId"]);
        assert_eq!(patch["content"], "B");
    }
}
