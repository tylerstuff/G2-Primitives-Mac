//! A heading is available on the stock navigation channel only while it
//! owns the display. No GPS, route, destination or stored location is sent.
use crate::{
    ble::Arm,
    display::{self, SessionEnd},
    fields::{Fields, Message},
    wire,
};
use anyhow::{Context, Result, bail, ensure};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::{future::Future, time::Duration};
use tokio::time::{Instant, MissedTickBehavior, interval, sleep, timeout};

const SERVICE: u8 = 8;
const POINTS: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u16")]
pub struct Heading(u16);

impl TryFrom<u16> for Heading {
    type Error = &'static str;
    fn try_from(degrees: u16) -> Result<Self, Self::Error> {
        if degrees < 360 {
            Ok(Self(degrees))
        } else {
            Err("Use a heading between 0 and 359 degrees")
        }
    }
}

impl Heading {
    pub fn turn(self, offset: i32) -> Self {
        Self((i32::from(self.0) + offset).rem_euclid(360) as u16)
    }
    pub fn direction(self) -> &'static str {
        POINTS[((usize::from(self.0) + 22) / 45) % 8]
    }
    pub fn label(self) -> String {
        format!("{:03}°  {}", self.0, self.direction())
    }
    pub fn strip(self) -> String {
        let step = (usize::from(self.0) + 22) % 45 / 9;
        let left = self.turn(-45).direction();
        let middle = self.direction();
        let right = self.turn(45).direction();
        format!(
            "|{}{left}{}[{middle}]{}{right}{}|",
            " ".repeat(4 - step),
            " ".repeat(step + 1),
            " ".repeat(5 - step),
            " ".repeat(step),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Heading(Heading),
    Calibrating,
    Calibrated,
    Ended,
    Ack { cmd: u32, id: u32 },
}

fn parse(bytes: &[u8]) -> Result<Option<Event>> {
    let message = Fields::parse(bytes)?;
    let cmd = message.number(1).unwrap_or(0);
    Ok(match cmd {
        15 => {
            let Some(info) = message.child(10)? else {
                return Ok(None);
            };
            // An empty, present compass message is protobuf's zero (north).
            let degrees = match info.number(1) {
                Some(n) if n < 360 => n as u16,
                None if info.0.is_empty() => 0,
                _ => return Ok(None),
            };
            Some(Event::Heading(Heading(degrees)))
        }
        16 => Some(Event::Calibrating),
        17 => Some(Event::Calibrated),
        13 => Some(Event::Ended),
        0 | 5 | 7 | 12 => {
            let Some(id) = message.number(2) else {
                return Ok(None);
            };
            let (branch, result) = if cmd == 7 { (5, 9) } else { (3, 1) };
            let Some(body) = message.child(branch)? else {
                return Ok(None);
            };
            let status = body.number(result).unwrap_or(0);
            ensure!(
                status == 0,
                "Navigation rejected command {cmd} (code {status})"
            );
            Some(Event::Ack {
                cmd: cmd as u32,
                id: id.try_into()?,
            })
        }
        _ => None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    Waiting,
    Align,
    Bearing(Heading),
}

impl Face {
    fn info(self) -> Message {
        let (degrees, strip) = match self {
            Self::Waiting => ("---".to_owned(), "Compass".into()),
            Self::Align => ("---".to_owned(), "Calibrating".into()),
            Self::Bearing(heading) => (format!("{:03}°", heading.0), heading.strip()),
        };
        // Reuse the built-in distance and road labels. No image, map or page definition.
        Message::default()
            .bytes(2, degrees.as_bytes())
            .bytes(3, strip.as_bytes())
    }
}

#[derive(Clone, Copy)]
enum Command {
    Start,
    Pulse,
    Show(Face),
    Stop,
}
impl Command {
    fn number(self) -> u32 {
        match self {
            Self::Start => 5,
            Self::Pulse => 0,
            Self::Show(_) => 7,
            Self::Stop => 12,
        }
    }
    fn encode(self, seq: u8, id: u32, mtu: u16) -> Result<Vec<Vec<u8>>> {
        let body = Message::default()
            .explicit(1, u64::from(self.number()))
            .number(2, id);
        let body = match self {
            Self::Show(face) => body.nested(5, face.info()),
            _ => body,
        };
        wire::frames(seq, [SERVICE, 0x20], body.0, mtu)
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Update {
    Ready,
    Face(Face),
    Displayed(wire::Receipt),
}

struct Link<'a, 'd> {
    right: &'a mut Arm<'d>,
    rx: wire::Receiver,
    seq: u8,
    id: u32,
}

impl Link<'_, '_> {
    async fn send(&mut self, cmd: Command) -> Result<wire::Receipt> {
        self.seq = self.seq.wrapping_add(1);
        self.id = self.id % 120 + 1;
        let frames = cmd.encode(self.seq, self.id, self.right.mtu())?;
        for frame in &frames {
            self.right.write(frame).await?;
        }
        Ok(wire::Receipt::for_frames(&frames))
    }

    async fn receive(&mut self) -> Result<Event> {
        loop {
            let value = self
                .right
                .events
                .next()
                .await
                .context("G2 disconnected during compass session")?;
            if let Some(body) = self.rx.service(&value.value, SERVICE)? {
                if std::env::var_os("G2_TRACE").is_some() {
                    eprintln!("Navigation RX {body:02x?}");
                }
                if let Some(event) = parse(&body)? {
                    return Ok(event);
                }
            }
        }
    }

    async fn active(&mut self, mut notify: impl FnMut(Update)) -> Result<SessionEnd> {
        let start_id = self.id;
        let mut ready = false;
        let mut last_rx = Instant::now();
        let mut timer = interval(Duration::from_millis(1450));
        timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut wanted = Face::Waiting;
        let mut sent = None;
        let mut pending: Option<(u32, wire::Receipt, Instant)> = None;
        let started = Instant::now();
        let mut calibrating = false;
        loop {
            let event = tokio::select! {
                _ = timer.tick() => {
                    ensure!(ready || started.elapsed() < Duration::from_secs(5),
                        "G2 did not open navigation");
                    ensure!(last_rx.elapsed() < Duration::from_secs(6),
                        "G2 stopped responding to the navigation heartbeat");
                    if let Some((_, _, at)) = pending {
                        ensure!(at.elapsed() < Duration::from_secs(4),
                            "G2 did not acknowledge the compass text");
                    }
                    self.send(Command::Pulse).await?;
                    continue;
                }
                event = self.receive() => event?,
            };
            last_rx = Instant::now();
            match event {
                Event::Ended => return Ok(SessionEnd::Glasses),
                Event::Ack { cmd: 5, id } if id == start_id => {
                    ready = true;
                    notify(Update::Ready);
                }
                Event::Ack { cmd: 7, id } => {
                    if let Some((expected, receipt, at)) = pending
                        && expected == id
                    {
                        pending = None;
                        notify(Update::Displayed(receipt.after(at.elapsed())));
                    }
                }
                Event::Heading(h) if !calibrating => {
                    wanted = Face::Bearing(h);
                    notify(Update::Face(wanted));
                }
                Event::Calibrating | Event::Calibrated => {
                    calibrating = event == Event::Calibrating;
                    wanted = if calibrating {
                        Face::Align
                    } else {
                        Face::Waiting
                    };
                    notify(Update::Face(wanted));
                }
                _ => {}
            }
            // No backlog. Keep just the latest bearing while a label change is in flight.
            if ready && pending.is_none() && sent != Some(wanted) {
                let at = Instant::now();
                let receipt = self.send(Command::Show(wanted)).await?;
                pending = Some((self.id, receipt, at));
                sent = Some(wanted);
            }
        }
    }
}

/// Keep reading the right arm until the caller changes apps, cancels or
/// the wearer closes navigation. Always release the display on the way out.
pub async fn track(
    right: &mut Arm<'_>,
    stop: impl Future<Output = ()>,
    notify: impl FnMut(Update),
) -> Result<SessionEnd> {
    let mut link = Link {
        right,
        rx: wire::Receiver::default(),
        seq: 8,
        id: 9,
    };
    link.send(Command::Start).await?;
    let result = tokio::select! {
        _ = stop => Ok(SessionEnd::Client),
        outcome = link.active(notify) => outcome,
    };
    if matches!(result, Ok(SessionEnd::Glasses)) {
        return result;
    }
    let closed = link.send(Command::Stop).await;
    // Some builds end silently, others report an exit. Drain the exit before
    // another app takes the display. Do not retry a stop after leaving this session.
    if closed.is_ok() {
        let _ = timeout(Duration::from_millis(350), async {
            while let Ok(event) = link.receive().await {
                if matches!(event, Event::Ended | Event::Ack { cmd: 12, .. }) {
                    break;
                }
            }
        })
        .await;
    }
    let reason = result?;
    closed?;
    Ok(reason)
}

pub async fn run(left: Arm<'_>, mut right: Arm<'_>, duration: Duration) -> Result<()> {
    display::handshake(&left, &right).await?;
    let start = Instant::now();
    let (mut fixes, mut uploads, mut total) = (0, 0, 0);
    let stop = async {
        tokio::select! {
            _ = sleep(duration) => {},
            _ = tokio::signal::ctrl_c() => {},
        }
    };
    track(&mut right, stop, |update| match update {
        Update::Ready => eprintln!("Navigation ready. Turn your head to change the heading."),
        Update::Face(Face::Align) => eprintln!("G2 requested calibration. Slowly look around."),
        Update::Face(Face::Waiting) => eprintln!("Waiting for a bearing…"),
        Update::Face(Face::Bearing(heading)) => {
            fixes += 1;
            println!(
                "{:.3}  {}   {}",
                start.elapsed().as_secs_f64(),
                heading.label(),
                heading.strip()
            );
        }
        Update::Displayed(receipt) => {
            uploads += 1;
            total += receipt.bytes;
            eprintln!(
                "Compass text  {} B  ack {} ms",
                receipt.bytes, receipt.ack_ms
            );
        }
    })
    .await?;
    eprintln!("{fixes} headings, {uploads} text updates, {total} display bytes.");
    if fixes == 0 {
        bail!("No compass heading received");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_real_compass_events_and_correlated_navigation_acks() {
        for (raw, event) in [
            (&[8, 15, 82, 2, 8, 90][..], Event::Heading(Heading(90))),
            (&[8, 15, 82, 2, 8, 68], Event::Heading(Heading(68))),
            (&[8, 5, 16, 10, 26, 0], Event::Ack { cmd: 5, id: 10 }),
            (&[8, 7, 16, 12, 42, 0], Event::Ack { cmd: 7, id: 12 }),
            (&[16, 14, 26, 0], Event::Ack { cmd: 0, id: 14 }),
            (&[8, 12, 16, 32, 26, 0], Event::Ack { cmd: 12, id: 32 }),
            (&[8, 13, 26, 0], Event::Ended),
        ] {
            assert_eq!(parse(raw).unwrap(), Some(event));
        }
        assert!(parse(&[8, 7, 16, 12, 42, 2, 72, 1]).is_err());
        assert!(parse(&[8, 5, 16, 10, 26, 2, 8, 1]).is_err());
        assert_eq!(parse(&[8, 7, 16, 10]).unwrap(), None);
    }

    #[test]
    fn north_is_distinct_from_missing_and_invalid_reports() {
        for (raw, expected) in [
            (&[8, 15, 82, 0][..], Some(Event::Heading(Heading(0)))),
            (&[8, 15, 82, 2, 8, 0], Some(Event::Heading(Heading(0)))),
            (
                &[8, 15, 82, 3, 8, 231, 2],
                Some(Event::Heading(Heading(359))),
            ),
            (&[8, 15, 82, 3, 8, 232, 2], None),
            (&[8, 15], None),
            (&[8, 15, 82, 2, 16, 1], None),
            (&[8, 16], Some(Event::Calibrating)),
            (&[8, 17], Some(Event::Calibrated)),
        ] {
            assert_eq!(parse(raw).unwrap(), expected);
        }
        assert!(parse(&[8, 15, 82, 2, 8]).is_err());
        assert!(Heading::try_from(360).is_err());
    }

    #[test]
    fn sectors_wrap_at_north_and_include_diagonals() {
        for (index, name) in POINTS.iter().enumerate() {
            let middle = Heading((index * 45) as u16);
            for offset in -22..=22 {
                assert_eq!(middle.turn(offset).direction(), *name);
            }
            assert_eq!(middle.turn(23).direction(), POINTS[(index + 1) % 8]);
            assert_eq!(middle.turn(-23).direction(), POINTS[(index + 7) % 8]);
        }
        assert_eq!(Heading(359).turn(1), Heading(0));
        assert_eq!(Heading(1).turn(-2), Heading(359));
        assert_eq!(Heading(0).strip(), "|  NW   [N]   NE  |");
        assert_eq!(Heading(359).strip(), Heading(0).strip());
        assert_ne!(Heading(345).strip(), Heading(15).strip());
        for d in 338..=382 {
            let strip = Heading(d % 360).strip();
            assert_eq!(strip.find("[N]"), Some(8));
        }
    }

    #[test]
    fn every_bearing_fits_one_navigation_write() {
        for degrees in 0..360 {
            let h = Heading(degrees);
            let nav = Command::Show(Face::Bearing(h))
                .encode(255, 120, 185)
                .unwrap();
            assert_eq!(nav.len(), 1);
            assert_eq!(nav[0][6..8], [8, 0x20]);
            assert!((43..=44).contains(&nav[0].len()));
        }
    }
}
