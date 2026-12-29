//! Direct, passive R1 diagnostics. For normal control, use the paired G2's events.
//! See [C1 packets](https://github.com/KennethAshley/even-g2-ring),
//! [short gesture reports](https://github.com/Mentra-Community/MentraOS)
//! and [battery reports](https://github.com/jimrandomh/faceclaw).

use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use btleplug::{
    api::{CharPropFlags, Peripheral as _},
    platform::Peripheral,
};
use futures_util::StreamExt;
use tokio::time::{interval, sleep, timeout};
use uuid::{Uuid, uuid};

pub const SERVICE_UUID: Uuid = uuid!("bae80001-4f05-4503-8e65-3af1f7329d1f");
const INPUT: Uuid = uuid!("bae80011-4f05-4503-8e65-3af1f7329d1f");
const BATTERY: Uuid = uuid!("0000180f-0000-1000-8000-00805f9b34fb");
const LEVEL: Uuid = uuid!("00002a19-0000-1000-8000-00805f9b34fb");

#[derive(Debug, PartialEq)]
enum Report {
    Gesture(&'static str),
    Battery(u8),
    OtherGlasses,
}

fn decode(bytes: &[u8]) -> Option<Report> {
    // Accept whole reports only. The final six bytes of a touch report contain
    // movement and clock data which may also resemble short gesture packets.
    let label = match bytes {
        [0, 9, 0x61, 0, kind, _, _, _, _, _, _] => match kind {
            0 => "hold",
            1 => "tap",
            2 => "double tap",
            4 => "swipe up",
            5 => "swipe down",
            8 => "release",
            9 => "tap then hold",
            10 => "touch down",
            _ => return None,
        },
        [0xff, 3, 0x20] => "hold",
        [0xff, 4, 1] => "tap",
        [0xff, 4, 2] => "double tap",
        // Community sources disagree on direction for the short form.
        [0xff, 5, _] => "swipe",
        [0, 9, 0x8b, 0, level @ 0..=100, _] => return Some(Report::Battery(*level)),
        [0, 1, 0x96, 0] => return Some(Report::OtherGlasses),
        _ => return None,
    };
    Some(Report::Gesture(label))
}

/// Caller owns the connection and disconnects on completion or cancellation.
pub async fn listen(device: &Peripheral, duration: Duration) -> Result<()> {
    let chars = device.characteristics();
    let input = chars
        .iter()
        .find(|c| c.service_uuid == SERVICE_UUID && c.uuid == INPUT)
        .context("R1 input characteristic missing")?;
    ensure!(
        input
            .properties
            .intersects(CharPropFlags::NOTIFY | CharPropFlags::INDICATE),
        "This R1 does not offer input notifications"
    );

    if let Some(level) = chars.iter().find(|c| {
        c.service_uuid == BATTERY && c.uuid == LEVEL && c.properties.contains(CharPropFlags::READ)
    }) {
        match timeout(Duration::from_secs(2), device.read(level)).await {
            Ok(Ok(value)) if matches!(value.as_slice(), [0..=100]) => {
                println!("R1 battery {}%", value[0]);
            }
            _ => eprintln!("R1 battery unavailable"),
        }
    }

    // Only C1 input. C2 can deliver unsolicited sensor records. Don't claim
    // the glasses role or change the ring's existing touch or binding settings.
    let mut events = device.notifications().await?;
    timeout(Duration::from_secs(5), device.subscribe(input))
        .await
        .context("Timed out subscribing to R1 input")?
        .context("Could not subscribe to R1 input")?;
    eprintln!("Listening directly to R1. A paired ring may send gestures only to the G2.");
    let mut check = interval(Duration::from_secs(2));
    let done = sleep(duration);
    tokio::pin!(done);
    let mut received = false;
    loop {
        tokio::select! {
            _ = &mut done => break,
            _ = check.tick() => {
                ensure!(timeout(Duration::from_secs(2), device.is_connected())
                    .await.context("R1 connection check timed out")??, "R1 disconnected");
            }
            value = events.next() => {
                let event = value.context("R1 notification stream ended")?;
                if event.service_uuid != SERVICE_UUID || event.uuid != INPUT {
                    continue;
                }
                match decode(&event.value) {
                    Some(Report::Gesture(label)) => {
                        received = true;
                        println!("R1 {label}");
                    }
                    Some(Report::Battery(level)) => println!("R1 battery {level}%"),
                    Some(Report::OtherGlasses) => bail!("R1 expects its paired glasses. Use the G2 for input."),
                    None => {}
                }
            }
        }
    }
    if !received {
        eprintln!("No direct R1 gestures received. Try the ring while showing a page on the G2.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Report::*, decode};

    #[test]
    fn decodes_touch_without_interpreting_clock_bytes() {
        let mut report = [0, 9, 0x61, 0, 4, 32, 16, 0xff, 4, 2, 0];
        assert_eq!(decode(&report), Some(Gesture("swipe up")));
        report[4] = 5;
        assert_eq!(decode(&report), Some(Gesture("swipe down")));
        report[4] = 0x7f;
        assert_eq!(decode(&report), None);
        assert_eq!(decode(&report[..10]), None);
    }

    #[test]
    fn short_reports_must_be_complete() {
        assert_eq!(decode(&[0xff, 4, 1]), Some(Gesture("tap")));
        assert_eq!(decode(&[0xff, 4, 2]), Some(Gesture("double tap")));
        assert_eq!(decode(&[0xff, 4]), None);
        assert_eq!(decode(&[0xff, 4, 1, 0]), None);
        assert_eq!(decode(&[]), None);
    }

    #[test]
    fn control_reports_are_distinct_from_gestures() {
        assert_eq!(decode(&[0, 9, 0x8b, 0, 100, 1]), Some(Battery(100)));
        assert_eq!(decode(&[0, 9, 0x8b, 0, 101, 0]), None);
        assert_eq!(decode(&[0, 1, 0x96, 0]), Some(OtherGlasses));
    }
}
