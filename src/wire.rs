//! G2 transport packets. The checksum protects the entire logical message,
//! even when it takes many characteristic writes to deliver it.
use anyhow::{Result, ensure};
use crc::{CRC_16_IBM_3740, Crc};

const CRC: Crc<u16> = Crc::<u16>::new(&CRC_16_IBM_3740);
const HEADER: usize = 8;
pub const HUB: [u8; 2] = [0xe0, 0x20];

/// Bytes written to the characteristic, including G2 framing. The timing
/// ends at firmware acknowledgement, not when the pixels become visible.
#[derive(serde::Deserialize, Debug, Clone, Copy, serde::Serialize)]
pub struct Receipt {
    pub bytes: usize,
    pub writes: usize,
    pub ack_ms: u64,
}
impl Receipt {
    pub fn for_frames(frames: &[Vec<u8>]) -> Self {
        Self {
            bytes: frames.iter().map(Vec::len).sum(),
            writes: frames.len(),
            ack_ms: 0,
        }
    }
    pub fn after(mut self, elapsed: std::time::Duration) -> Self {
        self.ack_ms = elapsed.as_millis() as u64;
        self
    }
}

pub fn frames(sequence: u8, service: [u8; 2], mut body: Vec<u8>, mtu: u16) -> Result<Vec<Vec<u8>>> {
    // Write commands use three bytes of ATT overhead. Stay below the firmware's
    // maximum even if CoreBluetooth negotiates a much larger MTU.
    let capacity = (usize::from(mtu).saturating_sub(3 + HEADER)).min(180);
    ensure!(capacity >= 12, "Unusable Bluetooth MTU {mtu}");
    body.extend(CRC.checksum(&body).to_le_bytes());
    let count = u8::try_from(body.len().div_ceil(capacity))?;
    let mut output = Vec::with_capacity(count as usize);
    for (i, chunk) in body.chunks(capacity).enumerate() {
        let mut frame = vec![0xaa, 0x21, sequence, chunk.len() as u8, count, i as u8 + 1];
        frame.extend(service);
        frame.extend(chunk);
        output.push(frame);
    }
    Ok(output)
}

#[derive(Default)]
pub struct Receiver {
    partial: Vec<u8>,
    expected: Option<(u8, u8, u8, u8)>,
}

impl Receiver {
    // Each arm has an independent reassembly buffer. Reject missing fragments
    // and malformed checksums before treating a notification as a reply.
    pub fn push(&mut self, bytes: &[u8]) -> Result<Option<Vec<u8>>> {
        self.service(bytes, HUB[0])
    }

    pub fn service(&mut self, bytes: &[u8], service: u8) -> Result<Option<Vec<u8>>> {
        let [0xaa, 0x12, seq, len, count, index, sid, flag, data @ ..] = bytes else {
            return Ok(None);
        };
        if *sid != service {
            return Ok(None);
        }
        ensure!(
            data.len() == *len as usize && *index > 0 && index <= count,
            "Invalid G2 frame header"
        );
        if *index == 1 {
            self.partial.clear();
        } else {
            ensure!(
                self.expected == Some((*seq, *flag, *count, *index)),
                "Out-of-order G2 reply"
            );
        }
        self.partial.extend(data);
        if index != count {
            self.expected = Some((*seq, *flag, *count, index + 1));
            return Ok(None);
        }
        self.expected = None;
        let mut payload = std::mem::take(&mut self.partial);
        ensure!(payload.len() >= 2, "Missing G2 checksum");
        let checksum_at = payload.len() - 2;
        let (body, received) = payload.split_at(checksum_at);
        ensure!(
            CRC.checksum(body).to_le_bytes() == received,
            "Bad G2 checksum"
        );
        payload.truncate(checksum_at);
        Ok(Some(payload))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_check_value() {
        assert_eq!(CRC.checksum(b"123456789"), 0x29b1);
    }

    #[test]
    fn large_payload_round_trip_at_various_mtu_boundaries() {
        for mtu in [50, 185, 247, 515] {
            for len in [0, 1, 173, 178, 179, 180, 3818] {
                let data = (0..len).map(|i| (i * 13) as u8).collect::<Vec<_>>();
                let mut receiver = Receiver::default();
                let mut result = None;
                for mut frame in frames(77, HUB, data.clone(), mtu).unwrap() {
                    assert!(frame.len() <= usize::from(mtu) - 3);
                    assert!(result.is_none());
                    frame[1] = 0x12;
                    result = receiver.push(&frame).unwrap();
                }
                assert_eq!(result, Some(data));
            }
        }
    }

    #[test]
    fn rejects_corrupt_and_incomplete_messages() {
        let mut rx = Receiver::default();
        let mut frames = frames(1, HUB, vec![9; 420], 247).unwrap();
        for f in &mut frames {
            f[1] = 0x12;
        }
        rx.push(&frames[0]).unwrap();
        assert!(rx.push(&frames[2]).is_err());
        frames[0][8] ^= 1;
        rx.push(&frames[0]).unwrap();
        rx.push(&frames[1]).unwrap();
        assert!(rx.push(&frames[2]).is_err());
        assert!(rx.push(&frames[0][..12]).is_err());
        assert!(frames.iter().all(|f| f[2] == 1));
    }
}
