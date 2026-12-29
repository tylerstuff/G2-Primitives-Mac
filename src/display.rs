//! A page session owns the right arm's EvenHub channel until the page closes.
use crate::{
    ble::Arm,
    bridge::Frame,
    picture::Picture,
    protocol::{self as p, Gesture, Reply},
    rate::{Meter, Pace, Rate, Timing},
    wire::{Receipt, Receiver},
};
use anyhow::{Context, Result, ensure};
use futures_util::StreamExt;
use std::{collections::VecDeque, time::Duration};
use tokio::time::{Instant, MissedTickBehavior, interval, sleep, timeout};

/// Which end of the connection requested the page close.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionEnd {
    Client,
    Glasses,
}

pub enum Content {
    Text(Vec<String>, p::Position),
    Image(Picture),
    Motion(Pace),
    Benchmark(Vec<Pace>),
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

async fn write(arm: &Arm<'_>, frames: Vec<Vec<u8>>) -> Result<()> {
    for (i, frame) in frames.iter().enumerate() {
        if i > 0 {
            sleep(ms(8)).await;
        }
        arm.write(frame).await?;
    }
    Ok(())
}

#[derive(Default)]
struct Input {
    pending: VecDeque<Gesture>,
    last_tap: Option<(Gesture, Instant)>,
    list: Option<u32>,
}

impl Input {
    fn focus(&mut self, page: &crate::Page) {
        let list = page.focused().filter(|id| {
            page.layer(*id)
                .is_some_and(|l| matches!(l.body, crate::Body::List { .. }))
        });
        if self.list != list {
            self.last_tap = None;
            self.list = list;
        }
    }

    // A focused list can send a row and a source in two separate packets.
    // Wait only for an incomplete list tap. Text and swipes stay immediate.
    fn deadline(&self) -> Option<Instant> {
        let (g, at) = self.last_tap?;
        if self.list.is_some()
            && self.pending.front() == Some(&g)
            && (g.source == 0 || g.index.is_none())
        {
            Some(at + ms(35))
        } else {
            None
        }
    }

    fn push(&mut self, gesture: Gesture, now: Instant) {
        // A single physical tap may be reported as both system and container
        // input. A container has no source ID. Keep deliberate repeated swipes.
        if matches!(gesture.kind, 0 | 3) {
            if let Some((last, at)) = self.last_tap
                && last.kind == gesture.kind
                && (last.source == 0 || gesture.source == 0 || last.source == gesture.source)
                && (last.index.is_none() || gesture.index.is_none() || last.index == gesture.index)
                && (last.target.is_none()
                    || gesture.target.is_none()
                    || last.target == gesture.target)
                && now.duration_since(at) < ms(350)
            {
                if let Some(prev) = self.pending.iter_mut().rev().find(|p| **p == last) {
                    if prev.source == 0 {
                        prev.source = gesture.source;
                    }
                    prev.target = prev.target.or(gesture.target);
                    prev.index = prev.index.or(gesture.index);
                    self.last_tap = Some((*prev, at));
                }
                return;
            }
            self.last_tap = Some((gesture, now));
        }
        self.pending.push_back(gesture);
    }
}

enum Incoming {
    Motion(p::Sample, Rate),
    Gesture(Gesture),
    Exit,
}

struct Hub<'a, 'd> {
    right: &'a mut Arm<'d>,
    rx: Receiver,
    sequence: u8,
    id: u32,
    input: Input,
    exited: bool,
    motion: Option<Pace>,
    timing: Option<Timing>,
    meter: Meter,
    // During a write we may receive multiple reports before its ACK.
    reports: VecDeque<(p::Sample, Rate)>,
}

impl Hub<'_, '_> {
    fn next(&mut self) -> u32 {
        self.id = self.id % 120 + 1;
        self.id
    }

    async fn receive(&mut self) -> Result<Reply> {
        let data = self
            .right
            .events
            .next()
            .await
            .context("G2 disconnected")?
            .value;
        if data.get(6) != Some(&0xe0) {
            return Ok(Reply::Other);
        }
        if std::env::var_os("G2_TRACE").is_some() {
            eprintln!("Hub RX {data:02x?}");
        }
        let Some(payload) = self.rx.push(&data)? else {
            return Ok(Reply::Other);
        };
        let reply = p::parse(&payload)?;
        // Keep input received during a write's acknowledgement wait.
        match reply {
            Reply::Gesture(gesture) => self.input.push(gesture, Instant::now()),
            Reply::Motion(sample) => {
                if self.motion.is_some() {
                    let now = Instant::now();
                    if let Some(timing) = &mut self.timing {
                        timing.record(now);
                    }
                    self.reports.push_back((sample, self.meter.record(now)));
                }
            }
            Reply::Exit => self.exited = true,
            _ => {}
        }
        Ok(reply)
    }

    async fn command(&mut self, request: p::Request) -> Result<()> {
        self.submit(request).await.map(|_| ())
    }

    async fn submit(&mut self, request: p::Request) -> Result<Receipt> {
        self.sequence = self.sequence.wrapping_add(1);
        let (expected, frames) = request.encode(self.sequence, self.right.mtu())?;
        let receipt = Receipt::for_frames(&frames);
        let sent = Instant::now();
        write(self.right, frames).await?;
        timeout(ms(3200), async {
            loop {
                let reply = self.receive().await?;
                ensure!(!self.exited, "The G2 closed the page");
                if expected.accepts(reply)? {
                    return Ok(receipt.after(sent.elapsed()));
                }
            }
        })
        .await
        .with_context(|| format!("No G2 acknowledgement for message {}", expected.id))?
    }

    async fn set_motion(&mut self, pace: Option<Pace>) -> Result<()> {
        if self.motion == pace {
            return Ok(());
        }
        if self.motion.is_some() {
            let id = self.next();
            self.command(p::imu(id, None))
                .await
                .context("Stopping motion")?;
            self.motion = None;
        }
        self.reports.clear();
        self.meter = Meter::default();
        if let Some(pace) = pace {
            let id = self.next();
            // Remember to stop even if the enable acknowledgement gets lost.
            self.motion = Some(pace);
            self.command(p::imu(id, Some(pace)))
                .await
                .context("Starting motion")?;
        }
        Ok(())
    }

    async fn benchmark(&mut self, paces: &[Pace], duration: Duration) -> Result<()> {
        for (i, pace) in paces.iter().copied().enumerate() {
            let id = self.next();
            let text = format!(
                "G2 MOTION   /   {pace}\n\nMeasuring   {} of {}",
                i + 1,
                paces.len()
            );
            let request = if i == 0 {
                p::show(id, &text, p::Position::default())
            } else {
                p::replace(id, &text)
            };
            self.command(request).await?;
            self.set_motion(Some(pace)).await?;
            let mut timer = interval(ms(1450));
            timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
            self.timing = Some(Timing::default());
            let done = sleep(duration);
            tokio::pin!(done);
            loop {
                tokio::select! {
                    _ = &mut done => break,
                    _ = timer.tick() => self.heartbeat().await?,
                    reply = self.next_event() => {
                        if matches!(reply?, Incoming::Exit) {
                            return Ok(());
                        }
                    }
                }
            }
            let timing = self.timing.take().context("Missing IMU timing data")?;
            self.set_motion(None).await?;
            println!("{}", timing.report(pace));
            ensure!(timing.samples() > 0, "No motion reports at {pace}");
        }
        Ok(())
    }

    async fn heartbeat(&mut self) -> Result<()> {
        let id = self.next();
        self.command(p::heartbeat(id)).await.context("G2 heartbeat")
    }

    async fn next_event(&mut self) -> Result<Incoming> {
        loop {
            if self.exited {
                return Ok(Incoming::Exit);
            }
            let waiting = self.input.deadline().filter(|t| *t > Instant::now());
            if waiting.is_none()
                && let Some(g) = self.input.pending.pop_front()
            {
                return Ok(Incoming::Gesture(g));
            }
            if let Some((sample, rate)) = self.reports.pop_front() {
                return Ok(Incoming::Motion(sample, rate));
            }
            if let Some(until) = waiting {
                if let Ok(reply) = tokio::time::timeout_at(until, self.receive()).await {
                    reply?;
                }
            } else {
                self.receive().await?;
            }
        }
    }

    async fn upload(&mut self, picture: &Picture) -> Result<()> {
        for (pass, (warmup, tile)) in picture.transfers().enumerate() {
            if !warmup {
                self.heartbeat().await?;
                eprintln!("Sending image tile {pass} of 4…");
            }
            let session = pass as u32 + 1;
            for (index, data) in tile.bmp.chunks(p::IMAGE_BLOCK).enumerate() {
                let id = self.next();
                self.command(p::fragment(id, tile, session, index, data))
                    .await
                    .with_context(|| {
                        format!("Uploading {} block {index}, session {session}", tile.name)
                    })?;
            }
        }
        Ok(())
    }

    async fn active(&mut self, mut content: Content, duration: Duration) -> Result<()> {
        sleep(ms(200)).await;
        match &content {
            Content::Text(pages, pos) => {
                let id = self.next();
                self.command(p::show(id, &pages[0], *pos))
                    .await
                    .context("Displaying text")?;
            }
            Content::Image(picture) => self.upload(picture).await?,
            Content::Benchmark(paces) => return self.benchmark(paces, duration).await,
            Content::Motion(pace) => {
                let id = self.next();
                self.command(p::show(
                    id,
                    "G2 MOTION\n\nWaiting for data…",
                    p::Position::default(),
                ))
                .await?;
                self.timing = Some(Timing::default());
                self.set_motion(Some(*pace)).await?;
            }
        }
        if let Some(pace) = self.motion {
            eprintln!("Reading G2 motion at {pace} for {}s.", duration.as_secs());
        } else {
            eprintln!(
                "G2 acknowledged the page. Listening for gestures for {}s.",
                duration.as_secs()
            );
        }
        let mut timer = interval(ms(1450));
        timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut updates = 0u64;
        let mut current = 0;
        let done = sleep(duration);
        tokio::pin!(done);
        loop {
            tokio::select! {
                _ = &mut done => {
                    if let (Some(pace), Some(timing)) = (self.motion, &self.timing) {
                        ensure!(timing.samples() > 0, "The G2 did not send motion samples");
                        // Drain samples received while awaiting the final display acknowledgement.
                        for (sample, rate) in self.reports.drain(..) {
                            print_sample(sample, rate);
                        }
                        eprintln!("{}; {updates} acknowledged text updates", timing.report(pace));
                    }
                    return Ok(());
                },
                _ = timer.tick() => self.heartbeat().await?,
                event = self.next_event() => match event? {
                    Incoming::Gesture(gesture) => {
                        println!("{} · {}", gesture.origin(), gesture.name());
                        if let Content::Text(pages,_) = &mut content && pages.len()>1 && gesture.kind<=3 {
                            let n=pages.len();
                            current=(current+if matches!(gesture.kind,0|2){1}else{n-1})%n;
                            let id=self.next();
                            self.command(p::replace(id,&pages[current])).await.context("Updating text")?;
                        }
                    }
                    Incoming::Motion(sample, rate) => {
                        print_sample(sample, rate);
                        // Send just the newest display frame if the link is congested.
                        if self.reports.is_empty() {
                            let id = self.next();
                            self.command(p::replace(id, &sample.label())).await?;
                            updates += 1;
                        }
                    }
                    Incoming::Exit => return Ok(()),
                }
            }
        }
    }
}

fn print_sample(sample: p::Sample, rate: Rate) {
    println!(
        "{:.3}  X {:+.4}  Y {:+.4}  Z {:+.4}",
        rate.elapsed_ms as f64 / 1000.,
        sample.x,
        sample.y,
        sample.z
    );
}

async fn open<'a, 'd>(right: &'a mut Arm<'d>, start: p::Request) -> Result<Hub<'a, 'd>> {
    write(right, p::launch(right.mtu())?).await?;
    sleep(ms(500)).await;
    let mut hub = Hub {
        right,
        rx: Receiver::default(),
        sequence: 0,
        id: 0,
        input: Input::default(),
        exited: false,
        motion: None,
        timing: None,
        meter: Meter::default(),
        reports: VecDeque::new(),
    };
    hub.command(start).await.context("Opening G2 page")?;

    Ok(hub)
}

pub async fn handshake(left: &Arm<'_>, right: &Arm<'_>) -> Result<()> {
    for frame in p::handshake(left.mtu().min(right.mtu()))? {
        left.write(&frame).await?;
        sleep(ms(18)).await;
        right.write(&frame).await?;
        sleep(ms(112)).await;
    }
    sleep(ms(500)).await;
    Ok(())
}

async fn finish(mut hub: Hub<'_, '_>, result: Result<()>) -> Result<()> {
    if hub.motion.is_some() {
        if let Err(error) = hub.set_motion(None).await {
            eprintln!("Could not confirm motion stop: {error}");
        }
        sleep(ms(80)).await;
    }
    if hub.exited {
        eprintln!("G2 closed the page.");
        return Ok(());
    }
    let id = hub.next();
    let closed = hub.command(p::close(id)).await.context("Closing G2 page");
    // G2 can emit the previous page's exit event *after* acknowledging
    // close. Consume it here so it cannot dismiss the next page on this link.
    if closed.is_ok() && !hub.exited {
        let _ = timeout(ms(400), async {
            while !hub.exited && hub.receive().await.is_ok() {}
        })
        .await;
    }
    if hub.exited {
        result
    } else {
        result.and(closed)
    }
}

pub async fn run(
    left: Arm<'_>,
    mut right: Arm<'_>,
    content: Content,
    duration: Duration,
) -> Result<()> {
    let start = match &content {
        Content::Text(..) | Content::Motion(..) | Content::Benchmark(..) => p::start_text(),
        Content::Image(picture) => p::start_image(picture),
    };
    handshake(&left, &right).await?;
    let mut hub = open(&mut right, start).await?;
    // Also release the page on Ctrl-C during uploads, or after a failed update.
    let result = tokio::select! {
        interrupted = tokio::signal::ctrl_c() => interrupted.map_err(Into::into),
        result = hub.active(content, duration) => result,
    };
    finish(hub, result).await
}

/// Mirror the most recent simulator snapshot. A watch channel coalesces
/// intermediate frames while the glasses acknowledge the current one.
pub async fn mirror(
    right: &mut Arm<'_>,
    mut frames: tokio::sync::watch::Receiver<Option<Frame>>,
    mut on_gesture: impl FnMut(Gesture),
    mut on_sample: impl FnMut(p::Sample, Rate, Pace),
    mut on_shown: impl FnMut(&Frame, bool, Receipt),
) -> Result<SessionEnd> {
    if frames.has_changed().is_err() || frames.borrow().is_none() {
        return Ok(SessionEnd::Client);
    }
    let mut ended = SessionEnd::Client;
    let mut hub = open(right, p::start_text()).await?;
    let result = async {
        sleep(ms(200)).await;
        let Some(mut shown) = frames.borrow_and_update().clone() else {
            return Ok(());
        };
        if frames.has_changed().is_err() {
            return Ok(());
        }
        hub.input.focus(&shown.page);
        let id = hub.next();
        let receipt = hub
            .submit(p::layout(id, &shown.page)?)
            .await
            .context("Displaying simulator page")?;
        hub.set_motion(shown.pace).await?;
        on_shown(&shown, true, receipt);

        let mut timer = interval(ms(1450));
        timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = timer.tick() => hub.heartbeat().await?,
                event = hub.next_event() => match event? {
                    Incoming::Gesture(gesture) => on_gesture(gesture),
                    Incoming::Motion(sample, rate) => {
                        if let Some(pace) = hub.motion {
                            on_sample(sample, rate, pace);
                        }
                    }
                    Incoming::Exit => {
                        ended = SessionEnd::Glasses;
                        return Ok(());
                    },
                },
                changed = frames.changed() => {
                    if changed.is_err() {
                        return Ok(());
                    }
                    let Some(next) = frames.borrow_and_update().clone() else { return Ok(()) };
                    if next == shown {continue;}
                    let patches=next.page.changed_text(&shown.page);
                    let layout=patches.is_none();
                    let mut receipt=Receipt{bytes:0,writes:0,ack_ms:0};
                    match patches {
                        None => {
                            hub.input.focus(&next.page);
                            let id = hub.next();
                            receipt = hub.submit(p::layout(id, &next.page)?).await.context("Installing G2 layout")?;
                        }
                        Some(dirty)=>{
                            for layer in dirty{
                                if let crate::Body::Text{text}=&layer.body{
                                    let id=hub.next();
                                    let ack=hub.submit(p::patch(id,layer.id,&layer.name(),text)).await.context("Updating a native text region")?;
                                    receipt.ack_ms+=ack.ack_ms;
                                    receipt.bytes+=ack.bytes;
                                    receipt.writes+=ack.writes;
                                }
                            }
                        }
                    }
                    hub.set_motion(next.pace).await?;
                    shown=next;
                    on_shown(&shown,layout,receipt);
                }
            }
        }
    }
    .await;
    if hub.exited {
        ended = SessionEnd::Glasses;
    }
    finish(hub, result).await?;
    Ok(ended)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_taps_join_source_and_row_in_either_order() {
        let mut page = crate::Page::new();
        page.put(crate::Layer::list(
            7,
            crate::Rect::FULL,
            vec!["A".into(), "B".into()],
        ))
        .unwrap();
        let tap = Gesture {
            source: 2,
            ..Default::default()
        };
        let row = Gesture {
            target: Some(7),
            index: Some(1),
            ..Default::default()
        };
        let now = Instant::now();
        for (a, b) in [(tap, row), (row, tap)] {
            let mut input = Input::default();
            input.focus(&page);
            input.push(a, now);
            assert_eq!(input.deadline(), Some(now + ms(35)));
            input.push(b, now + ms(12));
            assert!(input.deadline().is_none());
            assert_eq!(input.pending, [Gesture { source: 2, ..row }]);
            input.push(
                Gesture {
                    index: Some(0),
                    ..row
                },
                now + ms(200),
            );
            assert_eq!(input.pending.len(), 2);
        }
        let mut input = Input::default();
        input.push(tap, now);
        assert!(input.deadline().is_none());
    }

    #[test]
    fn filters_duplicate_taps_without_suppressing_swipes_or_other_sources() {
        let mut input = Input::default();
        let start = Instant::now();
        let tap = Gesture {
            kind: 0,
            source: 2,
            ..Default::default()
        };
        let swipe = Gesture {
            kind: 1,
            source: 0,
            ..Default::default()
        };
        let temple = Gesture {
            kind: 0,
            source: 3,
            ..Default::default()
        };
        input.push(tap, start);
        input.push(
            Gesture {
                kind: 0,
                source: 0,
                ..Default::default()
            },
            start + ms(20),
        );
        input.push(tap, start + ms(340));
        input.push(tap, start + ms(350));
        input.push(temple, start + ms(355));
        input.push(swipe, start + ms(370));
        input.push(swipe, start + ms(410));
        assert_eq!(input.pending, [tap, tap, temple, swipe, swipe]);
    }
}
