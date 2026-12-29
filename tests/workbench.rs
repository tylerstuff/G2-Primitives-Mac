//! Exercise the real server with an isolated loopback port. No hardware needed.
use anyhow::{Result, ensure};
use g2::{
    Page,
    local::{Action, Client, Control, Link, Mode, Source, Update},
};
use serde_json::{Value, json};
use std::{
    net::TcpListener,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn two_clients_share_the_page_and_independent_event_cursors() -> Result<()> {
    let port = TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port();
    let mut server = Server(
        Command::new(env!("CARGO_BIN_EXE_g2"))
            .args(["sim", "--port", &port.to_string()])
            .stdout(Stdio::null())
            .spawn()?,
    );
    let sim = Client::new(port);
    let base = format!("http://127.0.0.1:{port}");
    let start = Instant::now();
    let empty = loop {
        ensure!(
            server.0.try_wait()?.is_none(),
            "Simulator exited during startup"
        );
        if let Ok(state) = sim.state() {
            break state;
        }
        ensure!(
            start.elapsed() < Duration::from_secs(5),
            "Simulator startup timed out"
        );
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(empty.mirror, Link::Off);
    assert!(
        empty.device.is_none() && empty.motion.sample.is_none() && empty.page.layers.is_empty()
    );
    let page: Page = serde_json::from_str(include_str!("../examples/layout.json"))?;
    let exported: Value = serde_json::from_str(include_str!("../examples/enterprise-page.json"))?;
    assert_eq!(page.enterprise_parameters()?, exported);
    let first = sim.show(page.clone())?;
    assert_eq!(first.page, page);
    let layout = first.change.unwrap();
    assert_eq!(layout.mode, Mode::Layout);
    let response = minreq::get(format!("{base}/api/enterprise")).send()?;
    assert_eq!(
        serde_json::from_slice::<Value>(response.as_bytes())?,
        exported
    );
    let cursor = first.revision;
    let reader = thread::spawn(move || Client::new(port).events_after(cursor));
    let gesture = Action::Gesture {
        source: Source::Ring,
        kind: Control::SwipeDown,
    };
    let swipe = sim.send(gesture)?;
    let event = reader.join().expect("reader panicked")?;
    assert_eq!(event.revision, swipe.revision);
    assert!(!event.missed && !event.events[0].physical);
    assert!(matches!(
        event.events[0].update,
        Update::Input {
            source: Source::Ring,
            layer: Some(3),
            index: Some(1),
            ..
        }
    ));
    assert_eq!(sim.events_after(cursor)?.events[0].seq, event.events[0].seq);
    let second = sim.text(2, "2 / 3")?;
    let patch = second.change.unwrap();
    assert_eq!(patch.mode, Mode::Text);
    assert_eq!(patch.layers, [2]);
    assert_eq!(patch.writes, 1);
    assert!(patch.estimated_bytes < layout.estimated_bytes);
    assert_eq!(second.selection[&3], 1);
    assert_eq!(sim.text(2, "2 / 3")?.revision, second.revision);
    sim.send(Action::Motion { interval_ms: 100 })?;
    let sample = sim.send(Action::Sample {
        x: 0.5,
        y: -0.25,
        z: 1.0,
    })?;
    assert_eq!(sample.page, second.page);
    assert!(sample.last_write.is_none());
    let records = sim.events_after(second.revision)?;
    assert!(
        matches!(records.events[1].update,Update::Motion{sample, count:1} if sample.y == -0.25)
    );
    assert!(sim.send(Action::Focus { id: 500 }).is_err());
    assert!(sim.send(Action::Motion { interval_ms: 10 }).is_err());
    assert!(sim.text(3, "invalid list update").is_err());
    let post = |data: Value| {
        minreq::post(format!("{base}/api"))
            .with_header("Content-Type", "application/json")
            .with_body(data.to_string())
    };
    assert_eq!(post(json!({"action":"listen"})).send()?.status_code, 400);
    assert_eq!(
        post(json!({"action":"clear"}))
            .with_header("Origin", "https://example.invalid")
            .send()?
            .status_code,
        403
    );
    let after = sim.state()?;
    assert_eq!(after.page, second.page);
    assert_eq!(after.revision, sample.revision);
    assert_eq!(after.mirror, Link::Off);
    for path in ["/api/audio", "/facts.js", "/.env.local"] {
        assert_eq!(
            minreq::get(format!("{base}{path}")).send()?.status_code,
            404
        );
    }
    sim.send(Action::ClearEvents)?;
    assert!(sim.events_after(cursor)?.missed);
    assert_eq!(sim.state()?.page, second.page);
    assert!(sim.send(Action::Clear)?.page.layers.is_empty());
    Ok(())
}
