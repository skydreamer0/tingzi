//! A reusable loopback turn. The peer returns scripted text, never speech recognition.
use crate::{client, server};
use std::{
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

const FRAME: usize = 640;
const MAX_BYTES: usize = 16_000 * 2 * 120;
pub const MAX_WAV_FILE: u64 = (MAX_BYTES + 65_536) as u64;
pub type Outcome = Result<(), &'static str>;

#[derive(Clone, Default)]
pub struct Controls(Arc<AtomicU8>);
impl Controls {
    pub fn stop(&self) {
        self.0.fetch_max(1, Ordering::Release);
    }
    pub fn cancel(&self) {
        self.0.store(2, Ordering::Release);
    }
    pub fn cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire) == 2
    }
}

#[derive(Clone, Default)]
pub enum Source {
    #[default]
    Demo,
    Wav(Arc<[u8]>),
}
impl Source {
    fn frames(&self) -> usize {
        match self {
            Self::Demo => 180,
            Self::Wav(b) => b.len().div_ceil(FRAME),
        }
    }
    pub fn millis(&self) -> usize {
        match self {
            Self::Demo => self.frames() * 20,
            Self::Wav(b) => b.len() / 32,
        }
    }
    fn packet(&self, n: usize) -> Option<Vec<u8>> {
        if n >= self.frames() {
            return None;
        }
        match self {
            Self::Demo => Some(client::pcm_frame(n).to_vec()),
            Self::Wav(b) => {
                let mut v = vec![0; FRAME];
                let slice = &b[n * FRAME..(b.len()).min((n + 1) * FRAME)];
                v[..slice.len()].copy_from_slice(slice);
                Some(v)
            }
        }
    }
    pub fn wave(file: &[u8]) -> Result<Self, &'static str> {
        if file.len() > MAX_WAV_FILE as usize
            || file.get(..4) != Some(b"RIFF")
            || file.get(8..12) != Some(b"WAVE")
        {
            return Err("wav_header");
        }
        let u32at = |s: &[u8]| u32::from_le_bytes(s[..4].try_into().unwrap()) as usize;
        let u16at = |s: &[u8]| u16::from_le_bytes(s[..2].try_into().unwrap());
        let bound = 8usize.checked_add(u32at(&file[4..])).ok_or("wav_header")?;
        if bound != file.len() {
            return Err("wav_length");
        }
        let (mut i, mut fmt, mut pcm) = (12usize, false, None);
        while i < bound {
            let h = file.get(i..i + 8).ok_or("wav_chunk")?;
            let n = u32at(&h[4..]);
            let start = i + 8;
            let end = start.checked_add(n).ok_or("wav_chunk")?;
            let data = file.get(start..end).ok_or("wav_chunk")?;
            match &h[..4] {
                b"fmt " => {
                    if fmt
                        || n < 16
                        || u16at(data) != 1
                        || u16at(&data[2..]) != 1
                        || u32at(&data[4..]) != 16000
                        || u32at(&data[8..]) != 32000
                        || u16at(&data[12..]) != 2
                        || u16at(&data[14..]) != 16
                    {
                        return Err("wav_format");
                    }
                    fmt = true;
                }
                b"data" => {
                    if pcm.is_some() || n == 0 || n > MAX_BYTES || n % 2 != 0 {
                        return Err("wav_data");
                    }
                    pcm = Some(data);
                }
                _ => (),
            }
            i = end + (n % 2);
            if i > bound {
                return Err("wav_chunk");
            }
        }
        if !fmt {
            return Err("wav_format");
        }
        Ok(Self::Wav(Arc::from(pcm.ok_or("wav_data")?)))
    }
}

/// Bind an ephemeral IPv4 loopback listener and create our own matching pair.
/// No external URI, server address, auth secret, child executable or network binding is accepted.
pub fn run_mock(
    source: Source,
    controls: Controls,
    realtime: bool,
    mut show: impl FnMut(&str, &str),
) -> Outcome {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| "loopback_bind")?;
    let addr = listener.local_addr().map_err(|_| "loopback_addr")?;
    let client = TcpStream::connect_timeout(&addr, Duration::from_secs(2))
        .map_err(|_| "loopback_connect")?;
    let own = client.local_addr().map_err(|_| "loopback_addr")?;
    let (peer, peer_addr) = listener.accept().map_err(|_| "loopback_accept")?;
    drop(listener);
    if peer_addr != own {
        return Err("loopback_peer");
    }
    thread::scope(|scope| {
        let server = scope.spawn(move || server::embedded(peer));
        let start = Instant::now();
        let result = client::run_embedded(
            client,
            addr.port(),
            |n| source.packet(n),
            |n| {
                if realtime && n > 0 {
                    let t = start + Duration::from_millis(n as u64 * 20);
                    if let Some(d) = t.checked_duration_since(Instant::now()) {
                        thread::sleep(d.min(Duration::from_millis(20)));
                    }
                }
                match controls.0.load(Ordering::Acquire) {
                    2 => client::Control::Cancel,
                    1 => client::Control::Stop,
                    _ => client::Control::Continue,
                }
            },
            |k, v| {
                if k != "DELIVER" || !controls.cancelled() {
                    show(k, v);
                } else {
                    show("CANCELLED", "");
                }
            },
        );
        server
            .join()
            .map_err(|_| "peer_panic")?
            .map_err(|_| "peer_io")?;
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn wav(n: usize) -> Vec<u8> {
        let mut b = b"RIFF".to_vec();
        b.extend((n as u32 + 36).to_le_bytes());
        b.extend(b"WAVEfmt ");
        b.extend(16u32.to_le_bytes());
        b.extend([1, 0, 1, 0]);
        b.extend(16000u32.to_le_bytes());
        b.extend(32000u32.to_le_bytes());
        b.extend([2, 0, 16, 0]);
        b.extend(b"data");
        b.extend((n as u32).to_le_bytes());
        b.extend(vec![23; n]);
        b
    }
    #[test]
    fn wav_tail_padding_preserves_every_sample() {
        let s = Source::wave(&wav(642)).unwrap();
        assert_eq!(s.frames(), 2);
        let p = s.packet(1).unwrap();
        assert_eq!(p.len(), 640);
        assert_eq!(&p[..4], &[23, 23, 0, 0]);
        assert!(s.packet(2).is_none());
    }
    #[test]
    fn bad_format_length_and_duplicate_data_fail() {
        let mut b = wav(2);
        b[24] = 0;
        assert!(Source::wave(&b).is_err());
        let mut b = wav(2);
        b.pop();
        assert!(Source::wave(&b).is_err());
        let mut b = wav(2);
        b.extend(b"data\x02\0\0\0\0\0");
        b[4..8].copy_from_slice(&48u32.to_le_bytes());
        assert!(Source::wave(&b).is_err());
        assert!(Source::wave(&[]).is_err());
    }
    #[test]
    fn stop_cannot_undo_cancel() {
        let c = Controls::default();
        c.cancel();
        c.stop();
        assert!(c.cancelled());
    }
    #[test]
    fn scripted_pcm_loopback_delivers_once_only_after_interim() {
        let mut v = Vec::new();
        run_mock(Source::Demo, Controls::default(), false, |k, _| {
            v.push(k.to_string())
        })
        .unwrap();
        assert_eq!(v, ["READY", "INTERIM", "SEGMENT", "DELIVER"]);
    }
    #[test]
    fn released_before_first_packet_never_starts_a_scripted_transcript() {
        let c = Controls::default();
        c.stop();
        let mut events = vec![];
        run_mock(Source::Demo, c, false, |kind, _| {
            events.push(kind.to_owned())
        })
        .unwrap();
        assert_eq!(events, ["READY", "CANCELLED"]);
    }
    #[test]
    fn cancel_from_interim_never_delivers() {
        let c = Controls::default();
        let mut v = Vec::new();
        run_mock(Source::Demo, c.clone(), false, |k, _| {
            if k == "INTERIM" {
                c.cancel();
            }
            v.push(k.to_owned());
        })
        .unwrap();
        assert_eq!(v, ["READY", "INTERIM", "CANCELLED"]);
    }
    #[test]
    fn stop_on_interim_delivers_once() {
        let c = Controls::default();
        let mut v = Vec::new();
        run_mock(Source::Demo, c.clone(), false, |k, _| {
            if k == "INTERIM" {
                c.stop();
            }
            v.push(k.to_owned());
        })
        .unwrap();
        assert_eq!(v, ["READY", "INTERIM", "DELIVER"]);
    }
    #[test]
    fn short_wav_test_turn_needs_no_second_packet() {
        let mut v = Vec::new();
        run_mock(
            Source::wave(&wav(6)).unwrap(),
            Controls::default(),
            false,
            |k, _| v.push(k.to_owned()),
        )
        .unwrap();
        assert_eq!(v, ["READY", "INTERIM", "DELIVER"]);
    }
}
