//! Start the simulator first. This replaces the preview and never enables mirroring.
use anyhow::Result;
use g2::{Layer, Page, Rect, local::Client};

fn main() -> Result<()> {
    let port = std::env::args()
        .nth(1)
        .map(|s| s.parse())
        .transpose()?
        .unwrap_or(7820);
    let sim = Client::new(port);
    let mut page = Page::new();
    page.put(Layer::text(1, Rect::new(32, 24, 320, 42), "Choose a row"))?;
    page.put(Layer::text(2, Rect::new(382, 24, 162, 42), "0 / 3"))?;
    page.put(Layer::list(
        3,
        Rect::new(32, 92, 512, 156),
        vec!["First".into(), "Second".into(), "Third".into()],
    ))?;
    page.focus = Some(3);
    let installed = sim.show(page)?;
    println!("Page  {:?}", installed.change);

    // A single label update leaves the list and its selected row alone.
    let updated = sim.text(2, "1 / 3")?;
    println!("Label {:?}", updated.change);
    Ok(())
}
