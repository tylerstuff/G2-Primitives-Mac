//! Build a native G2 layout once and choose how to display it.
//!
//! [Page] and [Layer] are independent of the simulator and Bluetooth. Use the
//! [local client](local::Client) to share the workbench or start a [Bridge]
//! for a direct connection to the two temples.
//!
//! ```
//! use g2::{Layer, Page, Rect};
//! let mut page = Page::new();
//! page.put(Layer::text(1, Rect::new(32, 32, 240, 48), "Status"))?;
//! page.put(Layer::text(2, Rect::new(304, 32, 240, 48), "Idle"))?;
//! let previous = page.clone();
//! page.set_text(2, "Ready")?;
//! let changes = page.changed_text(&previous).unwrap();
//! assert_eq!(changes.len(), 1);
//! assert_eq!(changes[0].id, 2);
//! assert_eq!(changes[0].enterprise_text()?["content"], "Ready");
//! # Ok::<(), anyhow::Error>(())
//! ```
//!
//! With `g2 sim` running, clients can operate in parallel.
//!
//! ```no_run
//! use g2::local::{Client, Update};
//! let sim = Client::default();
//! let state = sim.text(1, "Ready")?;
//! let events = sim.events_after(state.revision)?;
//! for record in events.events {
//!     if let Update::Input { source, kind, .. } = record.update {
//!         println!("{source:?} {kind:?}");
//!     }
//! }
//! # Ok::<(), anyhow::Error>(())
//! ```
mod ble;
mod bridge;
mod cli;
mod compass;
mod discovery;
mod display;
mod enterprise;
mod fields;
pub mod local;
mod page;
mod picture;
mod protocol;
mod rate;
mod ring;
mod settings;
mod simulator;
mod wire;

pub use bridge::{Bridge, Event, Frame};
pub use page::{Body, HEIGHT, Layer, Page, Rect, WIDTH};
pub use protocol::{Gesture, Sample};
pub use rate::{Pace, Rate};
pub use settings::Snapshot;
pub use wire::Receipt;

#[doc(hidden)]
pub use cli::run_cli;
