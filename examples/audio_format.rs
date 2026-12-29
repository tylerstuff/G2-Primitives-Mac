//! Offline codec check for the 205-byte notification format reported by
//! even-g2-go. Uses a synthetic test signal. No Bluetooth, playback or files.
use anyhow::{Result, ensure};
use lc3::{Decoder, Encoder, Status};

const HZ: usize = 16_000;
const FRAME_SAMPLES: usize = 160;
const FRAME_BYTES: usize = 40;
const FRAMES: usize = 5;
const PAYLOAD: usize = FRAME_BYTES * FRAMES;
const PCM_SAMPLES: usize = FRAME_SAMPLES * FRAMES;

// This example only recognizes one reported format. Keep one stateful
// decoder per sending endpoint. Never use the trailer as a speaker ID.
fn decode_batch(decoder: &mut Decoder, packet: &[u8]) -> Result<[i16; PCM_SAMPLES]> {
    ensure!(
        packet.len() == PAYLOAD + 5,
        "Unexpected notification length"
    );
    let mut pcm = [0_i16; PCM_SAMPLES];
    let frames = packet[..PAYLOAD].as_chunks::<FRAME_BYTES>().0;
    for (frame, samples) in frames.iter().zip(pcm.as_chunks_mut::<FRAME_SAMPLES>().0) {
        ensure!(
            decoder.decode(Some(frame), samples)? == Status::Decoded,
            "Invalid LC3 frame"
        );
    }
    Ok(pcm)
}

fn main() -> Result<()> {
    let mut encoder = Encoder::new(10_000, HZ as u32, HZ as u32)?;
    let mut decoder = Decoder::new(10_000, HZ as u32, HZ as u32)?;
    let mut total = 0;
    let mut energy = 0_f64;
    for _ in 0..200 {
        let mut packet = [0_u8; PAYLOAD + 5];
        for frame in packet[..PAYLOAD].as_chunks_mut::<FRAME_BYTES>().0 {
            let input: [i16; FRAME_SAMPLES] = std::array::from_fn(|i| {
                let t = (total + i) as f64 / HZ as f64;
                (7500.0 * (std::f64::consts::TAU * (220.0 * t + 40.0 * t * t)).sin()) as i16
            });
            encoder.encode(&input, frame)?;
            total += FRAME_SAMPLES;
        }
        let pcm = decode_batch(&mut decoder, &packet)?;
        energy += pcm.iter().map(|&n| f64::from(n).powi(2)).sum::<f64>();
    }
    let rms = (energy / total as f64).sqrt();
    ensure!(
        (4_000.0..6_500.0).contains(&rms),
        "Unexpected signal energy"
    );
    println!(
        "Decoded {} synthetic LC3 frames into {total} mono PCM samples at {HZ} Hz.",
        total / FRAME_SAMPLES
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn synthetic_audio_round_trips() -> Result<()> {
        main()
    }
    #[test]
    fn reject_partial_packets_and_ignore_trailer() -> Result<()> {
        let mut decoder = Decoder::new(10_000, 16_000, 16_000)?;
        assert!(decode_batch(&mut decoder, &[0; PAYLOAD + 4]).is_err());
        assert!(decode_batch(&mut decoder, &[0; PAYLOAD + 6]).is_err());
        let mut encoder = Encoder::new(10_000, 16_000, 16_000)?;
        let mut packet = [0; PAYLOAD + 5];
        for frame in packet[..PAYLOAD].as_chunks_mut::<FRAME_BYTES>().0 {
            encoder.encode(&[400; FRAME_SAMPLES], frame)?;
        }
        let expected = decode_batch(&mut decoder, &packet)?;
        packet[PAYLOAD..].fill(255);
        let mut second = Decoder::new(10_000, 16_000, 16_000)?;
        assert_eq!(decode_batch(&mut second, &packet)?, expected);
        Ok(())
    }
}
