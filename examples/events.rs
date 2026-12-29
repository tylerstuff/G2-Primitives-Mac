//! Observe input and motion without taking over the display. Stop with Ctrl-C.
use anyhow::Result;
use g2::local::{Client, Update};

fn main() -> Result<()> {
    let port = std::env::args()
        .nth(1)
        .map(|s| s.parse())
        .transpose()?
        .unwrap_or(7820);
    let sim = Client::new(port);
    let mut cursor = sim.state()?.revision;
    eprintln!("Listening on port {port}. Try a swipe or a motion sample.");
    loop {
        let batch = sim.events_after(cursor)?;
        if batch.missed {
            cursor = sim.state()?.revision;
            eprintln!("History changed, resumed at revision {cursor}.");
            continue;
        }
        cursor = batch.revision;
        for record in batch.events {
            let origin = if record.physical { "device" } else { "sim" };
            match record.update {
                Update::Input {
                    source,
                    kind,
                    layer,
                    index,
                    held_ms,
                } => println!(
                    "{origin} {source:?} {kind:?} layer={layer:?} row={index:?} held_ms={held_ms:?}"
                ),
                Update::Motion { sample, .. } => println!("{origin} {sample:?}"),
                _ => {}
            }
        }
    }
}
