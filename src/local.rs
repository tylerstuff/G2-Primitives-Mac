//! Blocking Rust client for the local simulator. It never opens a Bluetooth
//! connection itself. The server owns the optional connection to the G2.
//! Use a separate worker or tokio::task::spawn_blocking in an async app.
use crate::{Layer, Page, Rate, Receipt, Sample, Snapshot};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Left,
    Right,
    Ring,
    /// The firmware reported a container event with no hardware source.
    Unknown,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Control {
    Tap,
    DoubleTap,
    SwipeUp,
    SwipeDown,
    LongPress,
    Release,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Page {
        page: Page,
    },
    Put {
        layer: Layer,
        #[serde(default)]
        focus: bool,
    },
    Text {
        id: Option<u32>,
        text: String,
    },
    Remove {
        id: u32,
    },
    Focus {
        id: u32,
    },
    Clear,
    Mirror {
        enabled: bool,
    },
    Motion {
        interval_ms: u32,
    },
    Sample {
        x: f32,
        y: f32,
        z: f32,
    },
    Gesture {
        source: Source,
        kind: Control,
    },
    ClearEvents,
}

#[derive(Debug, Deserialize)]
pub struct State {
    pub revision: u64,
    pub page: Page,
    pub focus: Option<u32>,
    /// A zero-based row for each list layer.
    pub selection: HashMap<u32, usize>,
    pub mirror: Link,
    pub mirror_error: Option<String>,
    pub device: Option<Snapshot>,
    pub last_write: Option<Receipt>,
    pub change: Option<Change>,
    pub motion: Motion,
    /// Up to 24 recent non-motion records, newest first.
    pub events: Vec<Record>,
}

#[derive(Debug, Deserialize)]
pub struct Motion {
    pub interval_ms: u32,
    pub sample: Option<Sample>,
    pub rate: Option<Rate>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Link {
    Off,
    Connecting,
    Live,
    Stopping,
}

#[derive(Debug, Deserialize)]
pub struct Change {
    pub mode: Mode,
    pub layers: Vec<u32>,
    pub estimated_bytes: usize,
    pub writes: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Layout,
    Text,
}

#[derive(Debug, Deserialize)]
pub struct Batch {
    pub revision: u64,
    /// Events were cleared, the server restarted or the buffer rolled over.
    /// Read a fresh state before acting on further events.
    pub missed: bool,
    /// All event types, oldest first.
    pub events: Vec<Record>,
}

#[derive(Debug, Deserialize)]
pub struct Record {
    pub seq: u64,
    pub time: String,
    pub physical: bool,
    #[serde(flatten)]
    pub update: Update,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Update {
    Input {
        source: Source,
        kind: Control,
        layer: Option<u32>,
        index: Option<usize>,
        held_ms: Option<u64>,
    },
    Motion {
        #[serde(flatten)]
        sample: Sample,
        count: u64,
    },
    Subscription {
        interval_ms: u32,
    },
    Display(Change),
    Link {
        state: Link,
        error: Option<String>,
    },
    Status,
    Ack {
        layout: bool,
        receipt: Receipt,
    },
}

/// A client of the loopback-only workbench. It has no background task or proxy.
#[derive(Debug, Clone, Copy)]
pub struct Client {
    port: u16,
}

impl Default for Client {
    fn default() -> Self {
        Self::new(7820)
    }
}

impl Client {
    pub fn new(port: u16) -> Self {
        Self { port }
    }

    fn url(self, path: &str) -> String {
        format!("http://127.0.0.1:{}/api{path}", self.port)
    }

    fn run<T: DeserializeOwned>(self, request: minreq::Request) -> Result<T> {
        let response = request
            .with_timeout(4)
            .with_follow_redirects(false)
            .send()
            .with_context(|| {
                format!(
                    "Cannot reach the G2 simulator on port {}. Start g2 sim first.",
                    self.port
                )
            })?;
        if response.status_code != 200 {
            let message = serde_json::from_slice::<serde_json::Value>(response.as_bytes())
                .ok()
                .and_then(|v| v["error"].as_str().map(str::to_owned))
                .unwrap_or_else(|| "Simulator request failed.".to_owned());
            bail!("HTTP {}  {message}", response.status_code);
        }
        serde_json::from_slice(response.as_bytes()).context("Invalid G2 simulator response")
    }

    pub fn state(self) -> Result<State> {
        self.run(minreq::get(self.url("/state")))
    }

    /// Wait up to 1.2 seconds for events after a revision. Advance the cursor
    /// to the returned revision even when the batch is empty.
    pub fn events_after(self, revision: u64) -> Result<Batch> {
        self.run(minreq::get(self.url(&format!("/events?after={revision}"))))
    }

    pub fn send(self, action: Action) -> Result<State> {
        self.run(
            minreq::post(self.url(""))
                .with_header("Content-Type", "application/json")
                .with_body(serde_json::to_vec(&action)?),
        )
    }

    /// Replace the page. Only changed text layers are written if geometry,
    /// styles, lists and focus are unchanged.
    pub fn show(self, page: Page) -> Result<State> {
        page.validate()?;
        self.send(Action::Page { page })
    }

    /// Update one layer. A missing ID creates a text layer with default geometry.
    pub fn text(self, id: u32, text: impl Into<String>) -> Result<State> {
        self.send(Action::Text {
            id: Some(id),
            text: text.into(),
        })
    }
}
