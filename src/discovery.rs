use crate::ring::SERVICE_UUID as R1_SERVICE;
use anyhow::{Context, Result, bail};
use btleplug::{
    api::{
        Central, CentralState, Manager as _, Peripheral as _, RetrievePeripheralsOptions,
        ScanFilter,
    },
    platform::{Manager, Peripheral},
};
use std::time::Duration;
use tokio::time::{sleep, timeout};
use uuid::{Uuid, uuid};

pub const G2_SERVICE: Uuid = uuid!("00002760-08c2-11e1-9073-0e8ac72e5450");

#[derive(Debug, Copy, Clone, Eq, Ord, PartialEq, PartialOrd)]
pub enum Role {
    Left,
    Right,
    Ring,
}

fn classify(name: &str, ring_service: bool) -> Option<Role> {
    let upper = name.trim().to_ascii_uppercase();
    if upper.starts_with("EVEN R1_")
        || upper == "EVEN R1"
        || (upper.starts_with("BCL60") && ring_service)
    {
        return Some(Role::Ring);
    }
    let mut fields = upper.split([' ', '_', '-']).filter(|s| !s.is_empty());
    if fields.next() != Some("EVEN") || fields.next() != Some("G2") {
        return None;
    }
    let mut sides = fields.filter_map(|s| match s {
        "L" | "LEFT" => Some(Role::Left),
        "R" | "RIGHT" => Some(Role::Right),
        _ => None,
    });
    let side = sides.next()?;
    sides.next().is_none().then_some(side)
}

pub struct Candidate {
    pub role: Role,
    pub device: Peripheral,
    pub name: String,
    serial: Option<[u8; 14]>,
    pub rssi: Option<i16>,
}

const ACCESS: &str = "Allow Bluetooth access for the launching app in System Settings > Privacy & Security > Bluetooth, then retry.";

pub async fn scan(seconds: u64, known_arms: Option<(&str, &str)>) -> Result<Vec<Candidate>> {
    let manager = Manager::new().await?;
    let adapter = timeout(Duration::from_secs(30), manager.adapters())
        .await
        .context(ACCESS)??
        .into_iter()
        .next()
        .context("No Bluetooth adapter found")?;
    match adapter.adapter_state().await? {
        CentralState::PoweredOn => (),
        CentralState::PoweredOff => bail!("Turn on Bluetooth on this Mac."),
        CentralState::Unknown => bail!("Bluetooth unavailable. {ACCESS}"),
    }
    eprintln!("Scanning for Even G2 and R1 for {seconds}s…");
    // CoreBluetooth may already have a connected peripheral that no longer advertises.
    // A previously discovered arm can stop advertising while its partner
    // remains visible. Retrieve the explicitly selected pair by UUID too.
    let mut options = RetrievePeripheralsOptions {
        services: Some(vec![G2_SERVICE, R1_SERVICE]),
        ..Default::default()
    };
    #[cfg(target_os = "macos")]
    if let Some((left, right)) = known_arms {
        options.identifiers = Some(vec![
            Uuid::parse_str(left).context("Invalid left arm ID")?.into(),
            Uuid::parse_str(right)
                .context("Invalid right arm ID")?
                .into(),
        ]);
    }
    let mut devices = adapter
        .retrieve_peripherals(options)
        .await
        .unwrap_or_default();
    adapter.start_scan(ScanFilter::default()).await?;
    sleep(Duration::from_secs(seconds)).await;
    adapter.stop_scan().await?;
    devices.extend(adapter.peripherals().await?);
    let mut found = Vec::new();
    for device in devices {
        let Some(p) = device.properties().await? else {
            continue;
        };
        let ring_service = p.services.contains(&R1_SERVICE);
        let names = [p.advertisement_name, p.local_name];
        let Some((role, name)) = names
            .into_iter()
            .flatten()
            .find_map(|name| classify(&name, ring_service).map(|role| (role, name)))
        else {
            continue;
        };
        if found
            .iter()
            .any(|c: &Candidate| c.device.id() == device.id())
        {
            continue;
        }
        let serial = p
            .manufacturer_data
            .get(&0x5245)
            .and_then(|m| m.get(..14))
            .filter(|s| s.iter().all(u8::is_ascii_graphic))
            .and_then(|s| s.try_into().ok());
        found.push(Candidate {
            role,
            device,
            name,
            serial,
            rssi: p.rssi,
        });
    }
    found.sort_by_key(|c| c.role);
    for c in &found {
        let signal = c.rssi.map(|n| format!("{n} dBm")).unwrap_or_default();
        eprintln!("{:?}  {:?}  {}  {signal}", c.role, c.name, c.device.id());
    }
    if found.is_empty() {
        eprintln!(
            "No Even devices found. Wake the glasses and ring near the Mac and temporarily turn off phone Bluetooth."
        );
    }
    Ok(found)
}

pub fn select<'a>(found: &'a [Candidate], role: Role, id: Option<&str>) -> Result<&'a Candidate> {
    let mut matches = found.iter().filter(|c| {
        c.role == role && id.is_none_or(|s| c.device.id().to_string().eq_ignore_ascii_case(s))
    });
    let first = matches.next().with_context(|| {
        format!("No matching {role:?} peripheral. Run g2 scan with the devices awake.")
    })?;
    if matches.next().is_some() {
        bail!("Several {role:?} peripherals nearby. Select the Bluetooth IDs reported by g2 scan.");
    }
    Ok(first)
}

pub fn pair(
    found: &[Candidate],
    left: Option<&str>,
    right: Option<&str>,
) -> Result<[Peripheral; 2]> {
    let l = select(found, Role::Left, left)?;
    let r = select(found, Role::Right, right)?;
    if let (Some(a), Some(b)) = (l.serial, r.serial) {
        if a != b {
            bail!("The left and right arms report different serial numbers.");
        }
        eprintln!("The two arms report the same serial number.");
    } else {
        let group = |s: &str| s.split('_').nth(1)?.parse::<u32>().ok();
        if let (Some(a), Some(b)) = (group(&l.name), group(&r.name))
            && a != b
        {
            bail!("The two G2 names have different group numbers.");
        }
    }
    Ok([l.device.clone(), r.device.clone()])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restrict_discovery() {
        assert_eq!(classify("Even G2_123_L_ABC", false), Some(Role::Left));
        assert_eq!(classify("EVEN G2_R_1234", false), Some(Role::Right));
        assert_eq!(classify("even r1_abcdef", false), Some(Role::Ring));
        assert_eq!(classify("BCL60", false), None);
        assert_eq!(classify("BCL60", true), Some(Role::Ring));
        for name in [
            "Even G1_L_1",
            "Even G2_123",
            "Even G2_L_R_",
            "Someone R1_123",
        ] {
            assert_eq!(classify(name, false), None);
        }
    }
}
