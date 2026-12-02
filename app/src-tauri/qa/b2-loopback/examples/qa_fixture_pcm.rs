//! Accept only 16 kHz signed little-endian mono PCM on stdin (never open audio devices).
//! Compare the production framer against an independent signed-PCM integer oracle.
#[path = "../../../src/audio/b2.rs"]
mod b2;
#[allow(dead_code)]
#[path = "../../../src/audio/pcm.rs"]
mod pcm;

use std::io::{self, Read};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // The QA corpus is short. Bound stdin even if a bad fixture is supplied.
    const MAX: u64 = 16_000 * 2 * 60;
    let mut bytes = Vec::new();
    io::stdin().take(MAX + 1).read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() % 2 != 0 || bytes.len() as u64 > MAX {
        return Err("expected 1..60s or a partial second of aligned PCM16LE".into());
    }
    let mut audio = b2::B2Audio::new(16_000).unwrap();
    let mut consumed = 0;
    let mut last_len = 640;
    let mut check = |packet: &[u8]| -> Result<(), ()> {
        if last_len != 640 || packet.is_empty() || packet.len() > 640 || packet.len() % 2 != 0 {
            return Err(());
        }
        last_len = packet.len();
        for out in packet.chunks_exact(2) {
            let input = bytes.get(consumed..consumed + 2).ok_or(())?;
            let n = i16::from_le_bytes([input[0], input[1]]) as i32;
            // The framer normalizes by 32768, then quantizes to 32767 toward zero.
            if i16::from_le_bytes([out[0], out[1]]) != ((n * 32767) / 32768) as i16 {
                return Err(());
            }
            consumed += 2;
        }
        Ok(())
    };
    for block in bytes.chunks(254) {
        let samples: Vec<_> = block
            .chunks_exact(2)
            .map(|v| pcm::normalized_i16(i16::from_le_bytes([v[0], v[1]])))
            .collect();
        audio
            .push_mono(&samples, &mut check)
            .map_err(|_| "PCM mismatch")?;
    }
    audio.finish(&mut check).map_err(|_| "tail mismatch")?;
    if consumed != bytes.len() {
        return Err("truncated PCM".into());
    }
    println!("{}", consumed / 2);
    Ok(())
}
