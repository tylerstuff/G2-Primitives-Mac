//! Read-only settings. Missing fields stay unknown, including charging state.
//! The two optical coordinates use the device's zero-valued protobuf defaults.
use crate::{
    ble::Arm,
    display,
    fields::{Fields, Message},
    wire,
};
use anyhow::{Context, Result, ensure};
use futures_util::StreamExt;
use serde::Serialize;
use std::time::Duration;
use tokio::time::timeout;

#[derive(serde::Deserialize, Debug, Clone, Serialize, PartialEq)]
pub struct Snapshot {
    pub battery_percent: Option<u64>,
    pub charging_code: Option<u64>,
    pub brightness_level: Option<u64>,
    pub auto_brightness: Option<bool>,
    pub display_height: u64,
    pub display_distance: u64,
    pub left_firmware: Option<String>,
    pub right_firmware: Option<String>,
    pub head_up_enabled: Option<bool>,
    pub head_up_angle: Option<u64>,
    pub wear_detection_enabled: Option<bool>,
    pub silent_mode: Option<bool>,
}

fn read_response(data: &[u8], id: u64) -> Result<Option<Snapshot>> {
    let reply = Fields::parse(data)?;
    if reply.number(2) != Some(id) {
        return Ok(None);
    }
    let Some(info) = reply.child(5)?.or(reply.child(4)?) else {
        return Ok(None);
    };
    if info.number(12).is_none() && info.number(2).is_none() && info.text(5).is_none() {
        return Ok(None);
    }
    let display_height = info.number(3).unwrap_or_default();
    let display_distance = info.number(4).unwrap_or_default();
    ensure!(
        display_height <= 12 && display_distance <= 2,
        "Unrecognized optical preset in settings reply."
    );
    let switch = |tag| match info.number(tag) {
        Some(0) => Some(false),
        Some(1) => Some(true),
        _ => None,
    };
    let version = |tag| {
        info.text(tag)
            .filter(|t| !t.is_empty() && t.len() <= 80 && !t.chars().any(char::is_control))
            .map(str::to_string)
    };
    Ok(Some(Snapshot {
        battery_percent: info.number(12).filter(|n| *n <= 100),
        charging_code: info.number(13),
        brightness_level: info.number(2),
        auto_brightness: switch(18),
        display_height,
        display_distance,
        left_firmware: version(5),
        right_firmware: version(6),
        head_up_enabled: switch(7),
        head_up_angle: info.number(8),
        wear_detection_enabled: switch(10),
        silent_mode: switch(14),
    }))
}

pub(crate) async fn snapshot(left: &mut Arm<'_>, right: &mut Arm<'_>) -> Result<Snapshot> {
    let id = 41;
    let query = Message::default()
        .number(1, 2)
        .number(2, id)
        .nested(4, Message::default().number(1, 1));
    let mut l = wire::Receiver::default();
    let mut r = wire::Receiver::default();
    for packet in wire::frames(8, [9, 0x20], query.0, left.mtu().min(right.mtu()))? {
        left.write(&packet).await?;
        right.write(&packet).await?;
    }
    timeout(Duration::from_secs(3), async {
        loop {
            let (rx, notification) = tokio::select! {
                n=left.events.next()=>(&mut l,n),
                n=right.events.next()=>(&mut r,n),
            };
            let data = notification.context("Glasses disconnected")?.value;
            if let Some(body) = rx.service(&data, 9)?
                && let Some(result) = read_response(&body, id.into())?
            {
                return Ok::<_, anyhow::Error>(result);
            }
        }
    })
    .await
    .context("No G2 settings reply")?
}
pub(crate) async fn read(mut left: Arm<'_>, mut right: Arm<'_>, height_only: bool) -> Result<()> {
    display::handshake(&left, &right).await?;
    let status = snapshot(&mut left, &mut right).await?;
    if height_only {
        println!(
            "Saved G2 display height {} / 12, distance preset {} / 2.",
            status.display_height, status.display_distance
        );
    } else {
        println!("{}", serde_json::to_string_pretty(&status)?);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshot_distinguishes_omitted_zero_from_unknown_status() {
        let msg = [8, 3, 16, 41, 42, 4, 32, 2, 96, 89];
        let s = read_response(&msg, 41).unwrap().unwrap();
        assert_eq!(
            (s.display_height, s.display_distance, s.battery_percent),
            (0, 2, Some(89))
        );
        assert!(s.wear_detection_enabled.is_none());
        assert_eq!(read_response(&msg, 40).unwrap(), None);
        assert_eq!(read_response(&[16, 41, 42, 0], 41).unwrap(), None);
    }
    #[test]
    fn never_claim_wearing_based_on_the_detection_preference() {
        let payload = Message::default().number(2, 41).nested(
            5,
            Message::default()
                .number(2, 6)
                .bytes(5, b"v1")
                .number(10, 1)
                .number(12, 255)
                .explicit(18, 0),
        );
        let s = read_response(&payload.0, 41).unwrap().unwrap();
        assert_eq!(s.left_firmware.as_deref(), Some("v1"));
        assert_eq!(s.battery_percent, None);
        assert_eq!(s.wear_detection_enabled, Some(true));
        assert_eq!(s.auto_brightness, Some(false));
    }
}
