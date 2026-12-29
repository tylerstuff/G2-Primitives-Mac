//! The BLE task is owned by one simulator session. No BLE scan runs until
//! the user explicitly requests mirroring. A stop signal releases both arms.
use crate::{
    Gesture, Pace, Page, Rate, Receipt, Sample, Snapshot, ble, discovery, display, settings,
};
use anyhow::{Context, Result};
use std::sync::mpsc::{self, Receiver, Sender};
use tokio::sync::watch;

/// A native display page and an optional motion subscription.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Frame {
    pub page: Page,
    pub pace: Option<Pace>,
}
/// Notifications sent by a direct Bluetooth session.
#[derive(Debug)]
pub enum Event {
    Gesture(Gesture),
    Motion(Sample, Rate, Pace),
    Status(Snapshot),
    /// The accepted frame, whether the layout was rebuilt and its display cost.
    Shown(Frame, bool, Receipt),
    Ended(Result<()>),
}
/// Direct connection to both G2 temples. Use [crate::local::Client] for the simulator.
pub struct Bridge {
    /// Drain continuously on a worker thread to avoid accumulating reports.
    pub events: Receiver<Event>,
    frames: watch::Sender<Option<Frame>>,
}

impl Bridge {
    /// Begin discovery within a running multi-threaded Tokio runtime. Pass
    /// optional CoreBluetooth IDs in left, right order to select a known pair.
    /// A successful return starts the task. The first [Event::Shown] confirms
    /// the native page was acknowledged.
    ///
    /// ```no_run
    /// use g2::{Bridge, Event, Frame, Layer, Rect};
    /// #[tokio::main]
    /// async fn main() -> anyhow::Result<()> {
    ///     let mut frame = Frame::default();
    ///     frame.page.put(Layer::text(1, Rect::FULL, "Tap to exit"))?;
    ///     let bridge = Bridge::start(frame, None)?;
    ///     tokio::task::spawn_blocking(move || {
    ///         for event in &bridge.events {
    ///             match event {
    ///                 Event::Gesture(g) if g.kind == 0 => bridge.stop(),
    ///                 Event::Ended(result) => return result,
    ///                 _ => {}
    ///             }
    ///         }
    ///         anyhow::bail!("Bluetooth session ended unexpectedly")
    ///     }).await?
    /// }
    /// ```
    pub fn start(initial: Frame, arms: Option<(String, String)>) -> Result<Self> {
        initial.page.validate()?;
        let (frames, mut rx) = watch::channel(Some(initial));
        let (report, events) = mpsc::channel();
        let handle = tokio::runtime::Handle::try_current()
            .context("Start the G2 bridge inside a Tokio runtime")?;
        std::thread::spawn(move || {
            let outcome = handle.block_on(run(&mut rx, &report, arms));
            let _ = report.send(Event::Ended(outcome));
        });
        Ok(Self { events, frames })
    }

    /// Queue the most recent frame. Intermediate frames can be coalesced.
    pub fn show(&self, frame: Frame) -> Result<()> {
        frame.page.validate()?;
        anyhow::ensure!(
            self.frames.receiver_count() > 0 && self.frames.borrow().is_some(),
            "Bridge is stopped."
        );
        self.frames.send_if_modified(|current| {
            if current.is_none() || current.as_ref() == Some(&frame) {
                return false;
            }
            *current = Some(frame);
            true
        });
        Ok(())
    }

    /// Request shutdown. Wait for [Event::Ended] before reconnecting.
    pub fn stop(&self) {
        self.frames.send_replace(None);
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn run(
    rx: &mut watch::Receiver<Option<Frame>>,
    report: &Sender<Event>,
    arms: Option<(String, String)>,
) -> Result<()> {
    let selected = arms.as_ref().map(|(l, r)| (l.as_str(), r.as_str()));
    let found = tokio::select! {
        _ = rx.wait_for(Option::is_none) => return Ok(()),
        result = discovery::scan(7, selected) => result?,
    };
    let [left, right] = discovery::pair(&found, selected.map(|a| a.0), selected.map(|a| a.1))?;
    let result = async {
        let connect = async {
            let l = ble::Arm::open(&left, "Left arm").await?;
            let r = ble::Arm::open(&right, "Right arm").await?;
            Ok::<_, anyhow::Error>((l, r))
        };
        let (mut l, mut r) = tokio::select! {
            _ = rx.wait_for(Option::is_none) => return Ok(()),
            result = connect => result?,
        };
        display::handshake(&l, &r).await?;
        // Status is optional. Older firmware may still accept the page.
        tokio::select! {
            _=rx.wait_for(Option::is_none)=>return Ok(()),
            status=settings::snapshot(&mut l,&mut r)=>{
                if let Ok(s)=status{let _=report.send(Event::Status(s));}
            }
        }
        display::mirror(
            &mut r,
            rx.clone(),
            |g| {
                let _ = report.send(Event::Gesture(g));
            },
            |sample, rate, pace| {
                let _ = report.send(Event::Motion(sample, rate, pace));
            },
            |frame, layout, receipt| {
                let _ = report.send(Event::Shown(frame.clone(), layout, receipt));
            },
        )
        .await?;
        Ok(())
    }
    .await;
    tokio::join!(ble::disconnect(&left), ble::disconnect(&right));
    result
}
