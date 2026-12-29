use crate::discovery::G2_SERVICE;
use anyhow::{Context, Result, ensure};
use btleplug::{
    api::{CharPropFlags, Characteristic, Peripheral as _, ValueNotification, WriteType},
    platform::Peripheral,
};
use futures_util::{StreamExt, stream::BoxStream};
use std::time::Duration;
use tokio::time::timeout;
use uuid::{Uuid, uuid};

const TX: Uuid = uuid!("00002760-08c2-11e1-9073-0e8ac72e5401");
const RX: Uuid = uuid!("00002760-08c2-11e1-9073-0e8ac72e5402");
const STREAM_SERVICE: Uuid = uuid!("00002760-08c2-11e1-9073-0e8ac72e6450");
const STREAM_RX: Uuid = uuid!("00002760-08c2-11e1-9073-0e8ac72e6402");

fn stream_notifications(c: &Characteristic) -> bool {
    c.service_uuid == STREAM_SERVICE
        && c.uuid == STREAM_RX
        && c.properties
            .intersects(CharPropFlags::NOTIFY | CharPropFlags::INDICATE)
}

pub async fn connect(p: &Peripheral, label: &str) -> Result<()> {
    eprintln!("Connecting to {label}…");
    timeout(Duration::from_secs(20), p.connect())
        .await
        .with_context(|| format!("{label} connection timed out"))??;
    timeout(Duration::from_secs(12), p.discover_services())
        .await
        .with_context(|| format!("{label} service discovery timed out"))??;
    eprintln!("{label} connected, MTU {}", p.mtu());
    Ok(())
}

pub async fn disconnect(p: &Peripheral) {
    if !matches!(
        timeout(Duration::from_secs(3), p.disconnect()).await,
        Ok(Ok(()))
    ) {
        eprintln!("Bluetooth disconnect not confirmed for {}", p.id());
    }
}

pub struct Arm<'a> {
    device: &'a Peripheral,
    tx: Characteristic,
    pub events: BoxStream<'static, ValueNotification>,
}

impl<'a> Arm<'a> {
    pub async fn open(device: &'a Peripheral, label: &str) -> Result<Self> {
        connect(device, label).await?;
        if std::env::var_os("G2_DEBUG").is_some() {
            for c in device.characteristics() {
                eprintln!("{} {} {:?}", c.service_uuid, c.uuid, c.properties);
            }
        }
        let control = |id| {
            device
                .characteristics()
                .into_iter()
                .find(|c| c.service_uuid == G2_SERVICE && c.uuid == id)
        };
        let tx = control(TX).context("G2 write characteristic missing")?;
        let rx = control(RX).context("G2 notification characteristic missing")?;
        ensure!(
            tx.properties
                .contains(CharPropFlags::WRITE_WITHOUT_RESPONSE)
                && rx
                    .properties
                    .intersects(CharPropFlags::NOTIFY | CharPropFlags::INDICATE),
            "Unexpected properties on G2 control channel"
        );
        let events = device
            .notifications()
            .await?
            .filter(|v| std::future::ready(v.uuid == RX && v.service_uuid == G2_SERVICE))
            .boxed();
        timeout(Duration::from_secs(6), device.subscribe(&rx))
            .await
            .context("Subscribing to G2 timed out")??;
        eprintln!("{label} control channel ready.");
        Ok(Self { device, tx, events })
    }

    pub fn mtu(&self) -> u16 {
        self.device.mtu()
    }

    /// Inspect the discovered GATT table only. This neither subscribes to
    /// STREAM nor sends audioControl. A match alone cannot confirm audio.
    pub fn has_audio_endpoint(&self) -> bool {
        self.device
            .characteristics()
            .iter()
            .any(stream_notifications)
    }

    pub async fn write(&self, frame: &[u8]) -> Result<()> {
        ensure!(
            frame.len() + 3 <= usize::from(self.mtu()),
            "G2 write exceeds the negotiated MTU"
        );
        timeout(
            Duration::from_secs(3),
            self.device
                .write(&self.tx, frame, WriteType::WithoutResponse),
        )
        .await
        .context("G2 write timed out")??;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_notifying_stream_characteristic_counts() {
        let mut c = Characteristic {
            uuid: STREAM_RX,
            service_uuid: STREAM_SERVICE,
            properties: CharPropFlags::NOTIFY,
            descriptors: Default::default(),
        };
        assert!(stream_notifications(&c));
        c.properties = CharPropFlags::READ | CharPropFlags::WRITE;
        assert!(!stream_notifications(&c));
        c.properties = CharPropFlags::INDICATE;
        assert!(stream_notifications(&c));
        c.service_uuid = G2_SERVICE;
        assert!(!stream_notifications(&c));
        c.uuid = RX;
        assert!(!stream_notifications(&c));
        c.service_uuid = STREAM_SERVICE;
        assert!(!stream_notifications(&c));
    }
}
