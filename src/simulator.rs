//! Loopback workbench. Display, motion and input are independent channels.
use crate::local::{Action, Control, Source};
use crate::{
    Body, Bridge, Event, Frame, Gesture, Layer, Pace, Page, Rate, Receipt, Rect, Sample, Snapshot,
    fields::Message,
    protocol::{self, Reply},
    rate::Meter,
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    io::Read,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::TryRecvError,
    },
    time::{Duration, Instant},
};
use tiny_http::{Header, Method, Request, Response, Server};

#[derive(Default)]
struct Studio {
    arms: Option<(String, String)>,
    bridge: Option<Bridge>,
    link: &'static str,
    error: Option<String>,
    frame: Frame,
    snapshot: Option<Snapshot>,
    receipt: Option<Receipt>,
    change: Option<Value>,
    revision: u64,
    events: VecDeque<Value>,
    sample: Option<Sample>,
    rate: Option<Rate>,
    meter: Meter,
    selection: HashMap<u32, usize>,
    pressed: HashMap<(bool, u64), Instant>,
}
impl Studio {
    fn new(arms: Option<(String, String)>) -> Self {
        Self {
            arms,
            link: "off",
            ..Default::default()
        }
    }
    fn record(&mut self, kind: &str, physical: bool, mut fields: Value) {
        self.revision += 1;
        fields["seq"] = json!(self.revision);
        fields["type"] = json!(kind);
        fields["physical"] = json!(physical);
        fields["time"] = json!(chrono::Local::now().format("%H:%M:%S%.3f").to_string());
        self.events.push_back(fields);
        if self.events.len() > 256 {
            self.events.pop_front();
        }
    }
    fn state(&self) -> Value {
        let latest: Vec<_> = self
            .events
            .iter()
            .rev()
            .filter(|e| e["type"] != "motion")
            .take(24)
            .collect();
        json!({
            "revision":self.revision, "page":self.frame.page, "focus":self.frame.page.focused(),
            "selection":self.selection, "mirror":self.link, "mirror_error":self.error,
            "device":self.snapshot,"last_write":self.receipt,"change":self.change,
            "motion":{"interval_ms":self.frame.pace.map_or(0,Pace::code),"sample":self.sample,"rate":self.rate},
            "events":latest
        })
    }
    fn since(&self, after: u64) -> Value {
        let reset = after > self.revision;
        let events: Vec<_> = self
            .events
            .iter()
            .filter(|e| reset || e["seq"].as_u64().unwrap() > after)
            .collect();
        let first = self
            .events
            .front()
            .and_then(|e| e["seq"].as_u64())
            .unwrap_or(self.revision.saturating_add(1));
        json!({"revision":self.revision,"missed":reset||after.saturating_add(1)<first,"events":events})
    }
    fn layout(&mut self, page: Page) -> Result<()> {
        page.validate()?;
        if self.frame.page.layers == page.layers && self.frame.page.focused() == page.focused() {
            return Ok(());
        }
        let mut target = self.frame.clone();
        target.page = page;
        let changed = target.page.changed_text(&self.frame.page);
        let layout = changed.is_none();
        let mut ids = Vec::new();
        let mut requests = Vec::new();
        if let Some(layers) = changed {
            for l in layers {
                if let Body::Text { text } = &l.body {
                    ids.push(l.id);
                    requests.push(protocol::patch(1, l.id, &l.name(), text));
                }
            }
        } else {
            requests.push(protocol::layout(1, &target.page)?);
        }
        let mut bytes = 0;
        let mut writes = 0;
        for req in requests {
            let (_, wire) = req.encode(1, 247)?;
            let r = Receipt::for_frames(&wire);
            bytes += r.bytes;
            writes += r.writes;
        }
        if let Some(bridge) = &self.bridge {
            bridge.show(target.clone())?;
        }
        if layout {
            self.selection.clear();
            for l in &target.page.layers {
                if matches!(l.body, Body::List { .. }) {
                    self.selection.insert(l.id, 0);
                }
            }
        }
        self.receipt = None;
        self.frame = target;
        let change = json!({"mode":if layout{"layout"}else{"text"},"layers":ids,"estimated_bytes":bytes,"writes":writes});
        self.record("display", false, change.clone());
        self.change = Some(change);
        Ok(())
    }
    fn gesture(&mut self, g: Gesture, physical: bool) {
        let source = match g.source {
            1 => "right",
            2 => "ring",
            3 => "left",
            _ => "unknown",
        };
        let kind = match g.kind {
            0 => "tap",
            1 => "swipe_up",
            2 => "swipe_down",
            3 => "double_tap",
            9 => "long_press",
            10 => "release",
            _ => return,
        };
        let key = (physical, g.source);
        let held_ms = match g.kind {
            9 => {
                self.pressed.entry(key).or_insert_with(Instant::now);
                None
            }
            10 => self.pressed.remove(&key).map(|t| t.elapsed().as_millis()),
            _ => None,
        };
        let target = g.target.or_else(|| self.frame.page.focused());
        let mut selected = None;
        if let Some(id) = target
            && let Some(Layer {
                body: Body::List { items },
                ..
            }) = self.frame.page.layer(id)
        {
            let cursor = self.selection.entry(id).or_default();
            if let Some(n) = g.index.map(|x| x as usize).filter(|&i| i < items.len()) {
                *cursor = n;
            } else if !physical {
                match g.kind {
                    1 => *cursor = cursor.saturating_sub(1),
                    2 => *cursor = (*cursor + 1).min(items.len() - 1),
                    _ => {}
                }
            }
            if !physical || g.index.is_some_and(|n| (n as usize) < items.len()) {
                selected = Some(*cursor);
            }
        }
        self.record(
            "input",
            physical,
            json!({"source":source,"kind":kind,"layer":target,"index":selected,"held_ms":held_ms}),
        );
    }
    fn accept_sample(&mut self, s: Sample, rate: Rate, real: bool) {
        self.sample = Some(s);
        self.rate = Some(rate);
        self.record(
            "motion",
            real,
            json!({"x":s.x,"y":s.y,"z":s.z,"count":rate.count}),
        );
    }
    fn reset_sensor(&mut self) {
        self.sample = None;
        self.rate = None;
        self.meter = Meter::default();
    }
    fn apply(&mut self, action: Action) -> Result<()> {
        let mut page = self.frame.page.clone();
        match action {
            Action::Page { page } => self.layout(page)?,
            Action::Put { layer, focus } => {
                let id = layer.id;
                page.put(layer)?;
                if focus {
                    page.focus = Some(id);
                }
                self.layout(page)?;
            }
            Action::Text { id, text } => {
                let id = id.unwrap_or(1);
                if page.layer(id).is_some() {
                    page.set_text(id, text)?;
                } else {
                    page.put(Layer::text(id, Rect::new(32, 88, 512, 200), text))?;
                }
                self.layout(page)?;
            }
            Action::Focus { id } => {
                page.focus = Some(id);
                self.layout(page)?;
            }
            Action::Remove { id } => {
                page.remove(id)?;
                self.layout(page)?;
            }
            Action::Clear => self.layout(Page::new())?,
            Action::Gesture { source, kind } => {
                let source = match source {
                    Source::Left => 3,
                    Source::Right => 1,
                    Source::Ring => 2,
                    Source::Unknown => bail!("Use left, right or ring."),
                };
                let kind = match kind {
                    Control::Tap => 0,
                    Control::DoubleTap => 3,
                    Control::SwipeUp => 1,
                    Control::SwipeDown => 2,
                    Control::LongPress => 9,
                    Control::Release => 10,
                };
                let buttons = Message::default().number(1, kind).number(2, source);
                let data = Message::default()
                    .number(1, 2)
                    .nested(13, Message::default().nested(3, buttons));
                let Reply::Gesture(g) = protocol::parse(&data.0)? else {
                    bail!("Unknown simulated input")
                };
                self.gesture(g, false);
            }
            Action::Sample { x, y, z } => {
                ensure!(
                    self.bridge.is_none(),
                    "Stop mirroring to inject a simulated motion sample."
                );
                ensure!(
                    [x, y, z]
                        .into_iter()
                        .all(|v| v.is_finite() && v.abs() <= 1000.),
                    "Invalid motion value."
                );
                let rate = self.meter.record(tokio::time::Instant::now());
                self.accept_sample(Sample { x, y, z }, rate, false);
            }
            Action::Motion { interval_ms } => {
                let pace = if interval_ms == 0 {
                    None
                } else {
                    Some(Pace::try_from(interval_ms).map_err(anyhow::Error::msg)?)
                };
                if self.frame.pace == pace && !(pace.is_none() && self.sample.is_some()) {
                    return Ok(());
                }
                let mut next = self.frame.clone();
                next.pace = pace;
                if let Some(bridge) = &self.bridge {
                    bridge.show(next.clone())?;
                }
                self.frame = next;
                self.reset_sensor();
                self.record("subscription", false, json!({"interval_ms":interval_ms}));
            }
            Action::Mirror { enabled } => {
                if enabled {
                    ensure!(
                        self.bridge.is_none(),
                        "A Bluetooth session is already active."
                    );
                    self.bridge = Some(Bridge::start(self.frame.clone(), self.arms.clone())?);
                    self.link = "connecting";
                    self.snapshot = None;
                    self.receipt = None;
                    self.error = None;
                    self.reset_sensor();
                    self.pressed.clear();
                } else if let Some(bridge) = &self.bridge {
                    bridge.stop();
                    self.link = "stopping";
                } else {
                    return Ok(());
                }
                self.record("link", false, json!({"state":self.link}));
            }
            Action::ClearEvents => {
                self.events.clear();
                self.revision += 1;
            }
        }
        Ok(())
    }
    fn refresh(&mut self) {
        while let Some(bridge) = &self.bridge {
            let ev = match bridge.events.try_recv() {
                Ok(ev) => ev,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    Event::Ended(Err(anyhow::anyhow!("Bluetooth task ended")))
                }
            };
            match ev {
                Event::Gesture(g) => self.gesture(g, true),
                Event::Motion(s, r, p) if self.frame.pace == Some(p) => {
                    self.accept_sample(s, r, true)
                }
                Event::Status(s) => {
                    self.snapshot = Some(s);
                    self.record("status", true, json!({}));
                }
                Event::Shown(frame, layout, receipt) if self.link != "stopping" => {
                    if self.link != "live" {
                        self.link = "live";
                        self.record("link", true, json!({"state":"live"}));
                    }
                    if frame.page == self.frame.page && receipt.writes > 0 {
                        self.receipt = Some(receipt);
                    }
                    if receipt.writes > 0 {
                        self.record("ack", true, json!({"layout":layout,"receipt":receipt}));
                    }
                }
                Event::Ended(res) => {
                    self.bridge = None;
                    self.link = "off";
                    self.reset_sensor();
                    self.error = res.err().map(|e| format!("{e:#}"));
                    self.snapshot = None;
                    self.receipt = None;
                    self.pressed.clear();
                    self.record("link", true, json!({"state":"off","error":self.error}));
                }
                _ => {}
            }
        }
    }
}
fn reply(request: Request, status: u16, mime: &str, bytes: impl Into<Vec<u8>>) {
    let response = Response::from_data(bytes)
        .with_status_code(status)
        .with_header(Header::from_bytes("Content-Type", mime).unwrap())
        .with_header(Header::from_bytes("Cache-Control", "no-store").unwrap())
        .with_header(
            Header::from_bytes(
                "Permissions-Policy",
                "microphone=(), camera=(), geolocation=()",
            )
            .unwrap(),
        )
        .with_header(
            Header::from_bytes(
                "Content-Security-Policy",
                "default-src 'self'; frame-ancestors 'none'; object-src 'none'; base-uri 'none'",
            )
            .unwrap(),
        );
    let _ = request.respond(response);
}

fn answer(req: Request, status: u16, value: Value) {
    reply(
        req,
        status,
        "application/json; charset=utf-8",
        value.to_string(),
    );
}
fn post(req: &mut Request, studio: &mut Studio) -> Result<()> {
    ensure!(
        req.headers().iter().any(|h| h.field.equiv("Content-Type")
            && h.value.as_str().split(';').next() == Some("application/json")),
        "Use application/json."
    );
    let mut data = Vec::new();
    req.as_reader().take(32769).read_to_end(&mut data)?;
    ensure!(data.len() <= 32768, "Requests can contain at most 32 KiB.");
    studio.apply(serde_json::from_slice(&data)?)
}
struct Watch {
    request: Request,
    after: u64,
    deadline: Instant,
    events_only: bool,
}
impl Watch {
    fn respond(self, studio: &Studio) {
        answer(
            self.request,
            200,
            if self.events_only {
                studio.since(self.after)
            } else {
                studio.state()
            },
        );
    }
}
pub fn serve(port: u16, arms: Option<(String, String)>) -> Result<()> {
    let addr = format!("127.0.0.1:{port}");
    let host = format!("localhost:{port}");
    let server = Server::http(&addr).map_err(|e| anyhow::anyhow!("Cannot serve {addr}: {e}"))?;
    let mut studio = Studio::new(arms);
    let mut listeners: VecDeque<Watch> = VecDeque::new();
    let stopping = Arc::new(AtomicBool::new(false));
    let flag = stopping.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            flag.store(true, Ordering::Relaxed);
        }
    });
    eprintln!("G2 Primitives   http://{addr}/   (Ctrl-C to stop)");
    loop {
        studio.refresh();
        if stopping.load(Ordering::Relaxed) {
            if let Some(b) = &studio.bridge {
                b.stop();
            } else {
                break;
            }
        }
        while listeners
            .front()
            .is_some_and(|w| w.after != studio.revision || w.deadline <= Instant::now())
        {
            if let Some(w) = listeners.pop_front() {
                w.respond(&studio);
            }
        }
        let ms = if studio.bridge.is_some() {
            12
        } else if !listeners.is_empty() {
            50
        } else {
            400
        };
        let Some(mut request) = server.recv_timeout(Duration::from_millis(ms))? else {
            continue;
        };
        let header = |name| {
            request
                .headers()
                .iter()
                .find(|x| x.field.equiv(name))
                .map(|x| x.value.as_str())
        };
        if !header("Host").is_some_and(|h| h == addr || h == host)
            || header("Origin")
                .is_some_and(|v| v != format!("http://{addr}") && v != format!("http://{host}"))
        {
            reply(request, 403, "text/plain", "Local requests only");
            continue;
        }
        let url = request.url().to_owned();
        match (request.method(), url.as_str()) {
            (&Method::Get, "/") => reply(
                request,
                200,
                "text/html; charset=utf-8",
                include_str!("../web/index.html"),
            ),
            (&Method::Get, "/style.css") => {
                reply(request, 200, "text/css", include_str!("../web/style.css"))
            }
            (&Method::Get, "/ui.js") => reply(
                request,
                200,
                "text/javascript",
                include_str!("../web/ui.js"),
            ),
            (&Method::Get, "/favicon.ico") => reply(request, 204, "text/plain", ""),
            (&Method::Get, "/api/state") => answer(request, 200, studio.state()),
            (&Method::Get, "/api/events") => answer(request, 200, studio.since(0)),
            (&Method::Get, "/api/enterprise") => match studio.frame.page.enterprise_parameters() {
                Ok(params) => answer(request, 200, params),
                Err(e) => answer(request, 400, json!({"error": e.to_string()})),
            },
            (&Method::Get, "/api/features") => reply(
                request,
                200,
                "application/json",
                include_str!("../web/features.json"),
            ),
            (&Method::Get, p)
                if p.starts_with("/api/state?after=") || p.starts_with("/api/events?after=") =>
            {
                let Ok(after) = p.split_once('=').unwrap().1.parse::<u64>() else {
                    answer(request, 400, json!({"error":"Use a numeric revision."}));
                    continue;
                };
                let watch = Watch {
                    request,
                    after,
                    events_only: p.starts_with("/api/events"),
                    deadline: Instant::now() + Duration::from_millis(1200),
                };
                if after != studio.revision {
                    watch.respond(&studio);
                } else if listeners.len() < 24 {
                    listeners.push_back(watch);
                } else {
                    answer(watch.request, 429, json!({"error":"Too many listeners."}));
                }
            }
            (&Method::Post, "/api") => match post(&mut request, &mut studio) {
                Ok(()) => answer(request, 200, studio.state()),
                Err(e) => answer(request, 400, json!({"error":e.to_string()})),
            },
            _ => reply(request, 404, "text/plain", "Not found"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn send(studio: &mut Studio, v: Value) -> Result<()> {
        studio.apply(serde_json::from_value(v)?)
    }
    #[test]
    fn display_motion_and_input_are_independent() {
        let mut s = Studio::new(None);
        send(&mut s, json!({"action":"text","text":"North"})).unwrap();
        let page = s.frame.page.clone();
        send(&mut s, json!({"action":"motion","interval_ms":100})).unwrap();
        send(&mut s, json!({"action":"sample","x":2.0,"y":-1.0,"z":0})).unwrap();
        for kind in [
            "long_press",
            "release",
            "tap",
            "swipe_up",
            "swipe_down",
            "double_tap",
        ] {
            send(
                &mut s,
                json!({"action":"gesture","kind":kind,"source":"ring"}),
            )
            .unwrap();
            assert_eq!(s.events.back().unwrap()["kind"], kind);
        }
        assert_eq!(s.frame.page, page);
        assert_eq!(s.state()["motion"]["sample"]["x"], 2.0);
        assert!(s.events[4]["held_ms"].is_number());
        assert_eq!(s.since(3)["events"].as_array().unwrap().len(), 6);
        assert!(s.bridge.is_none());
    }
    #[test]
    fn changes_are_validated_before_any_frame_reaches_bluetooth() {
        let mut s = Studio::new(None);
        for bad in [
            json!({"action":"motion","interval_ms":10}),
            json!({"action":"focus","id":2}),
            json!({"action":"listen"}),
            json!({"action":"text","text":"hello","fake":true}),
        ] {
            assert!(send(&mut s, bad).is_err());
        }
        assert_eq!(s.revision, 0);
        send(&mut s, json!({"action":"text","text":"test"})).unwrap();
        assert_eq!(s.state()["change"]["mode"], "layout");
        send(&mut s, json!({"action":"text","text":"ok"})).unwrap();
        assert_eq!(s.state()["change"]["layers"], json!([1]));
        assert_eq!(s.state()["change"]["writes"], 1);
        send(&mut s, json!({"action":"text","text":"ok"})).unwrap();
        assert_eq!(s.revision, 2);
    }
    #[test]
    fn list_focus_and_missed_event_signal() {
        let mut s = Studio::new(None);
        s.apply(Action::Put {
            layer: Layer::list(5, Rect::FULL, vec!["A".into(), "B".into()]),
            focus: true,
        })
        .unwrap();
        s.apply(Action::Gesture {
            source: Source::Right,
            kind: Control::SwipeDown,
        })
        .unwrap();
        assert_eq!(s.state()["selection"]["5"], 1);
        for _ in 0..259 {
            s.apply(Action::Gesture {
                source: Source::Left,
                kind: Control::Tap,
            })
            .unwrap();
        }
        let result = s.since(0);
        assert_eq!(result["missed"], true);
        assert_eq!(result["events"].as_array().unwrap().len(), 256);
        assert_eq!(s.since(s.revision)["events"], json!([]));
    }
}
