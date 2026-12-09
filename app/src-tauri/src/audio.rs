//! Microphone capture: records the chosen input and hands back 16 kHz mono WAV bytes.

#[cfg(target_os = "macos")]
use cpal_coreaudio as cpal;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::borrow::Cow;
use std::io::{ErrorKind, Read};
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub(crate) mod b2;
#[path = "audio/b2/native.rs"]
pub(crate) mod b2_native;
mod denoise;
mod meter_lease;
mod pcm;
mod segments;
use pcm::{filter_radius, mono_frames, resample_span, s16le, TARGET_RATE};
use segments::Segmenter;

const DAMAGED: &str = "錄音資料損毀";
const INTERRUPTED: &str = "錄音中斷";
pub const MICROPHONE_LOST: &str = "麥克風在錄音中斷線";
const MICROPHONE_LOST_EMPTY: &str = "麥克風在錄音中斷線，沒有可辨識的內容";
/// Recording stops by itself after ten minutes.
pub const LONGEST_SECONDS: usize = 600;

pub struct Recorder {
    stop: Sender<()>,
    worker: JoinHandle<Result<FinishedCapture, String>>,
    info: CaptureInfo,
    failed: Arc<AtomicBool>,
    /// Set when the chosen microphone could not be used and the Windows default records instead.
    substitute: Option<String>,
}

pub struct CaptureInfo {
    pub name: String,
    pub rate: u32,
    pub channels: u16,
    pub format: cpal::SampleFormat,
}

#[derive(Debug, PartialEq, Eq)]
pub struct CaptureLevels {
    pub captured_ms: usize,
    pub kept_ms: usize,
    pub peak_dbfs: i32,
    pub rms_dbfs: i32,
    pub gain_db: i32,
    pub speech_detected: bool,
}

pub struct FinishedCapture {
    pub levels: CaptureLevels,
    pub failed: bool,
    pub noise_suppression: bool,
    pub wav: Result<Vec<u8>, String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Segment {
    pub recording_id: u64,
    pub sequence: usize,
    pub start: usize,
    pub end: usize,
}

pub enum SegmentEvent {
    Ready(Segment),
    Incomplete,
}

#[derive(Clone)]
pub struct SegmentAudio {
    samples: Arc<Mutex<Vec<f32>>>,
    rate: u32,
    noise_suppression: bool,
}

impl SegmentAudio {
    pub fn encode(&self, range: Range<usize>) -> Result<Vec<u8>, String> {
        let (samples, origin, range) = self.snapshot(range.start, Some(range.end))?;
        let body = &samples[range.start - origin..range.end - origin];
        let rms = sound(body, self.rate).map(|(start, end)| levels(&body[start..end]).1);
        Ok(encode_span(&samples, self.rate, origin, range, rms, self.noise_suppression).0)
    }

    fn snapshot(&self, start: usize, end: Option<usize>) -> Result<(Vec<f32>, usize, Range<usize>), String> {
        let samples = self.samples.lock().map_err(|_| DAMAGED.to_string())?;
        let range = start..end.unwrap_or(samples.len());
        if samples.get(range.clone()).is_none() {
            return Err(DAMAGED.into());
        }
        let margin = if self.rate == TARGET_RATE {
            0
        } else {
            // A rounded output boundary can start just before the requested input;
            // supply that sample and the FIR's neighbours, bounded by what was captured.
            filter_radius(self.rate) + self.rate.div_ceil(TARGET_RATE) as usize + 1
        };
        let origin = range.start.saturating_sub(margin);
        let end = range.end.saturating_add(margin).min(samples.len());
        Ok((samples[origin..end].to_vec(), origin, range))
    }

    /// How long this many samples of the recording last.
    pub fn millis(&self, samples: usize) -> usize {
        samples * 1000 / (self.rate as usize).max(1)
    }

    /// The recording from sample `start` to its end, trimmed like a whole recording; None when too
    /// little sound is left there to be worth recognising. Call it after the recording has stopped.
    pub fn encode_from(&self, start: usize) -> Result<Option<Vec<u8>>, String> {
        let (samples, origin, range) = self.snapshot(start, None)?;
        let body = &samples[range.start - origin..range.end - origin];
        let Some((first, last)) = sound(body, self.rate) else { return Ok(None) };
        if shorter_than_word(last - first, self.rate) {
            return Ok(None);
        }
        let rms = levels(&body[first..last]).1;
        let kept = trim_range(body.len(), self.rate, Some((first, last)));
        if start == 0 {
            // Nothing was committed: preserve the whole-recording trim/filter behaviour.
            return Ok(Some(encode(&body[kept], self.rate, Some(rms), self.noise_suppression).0));
        }
        let range = start + kept.start..start + kept.end;
        Ok(Some(encode_span(&samples, self.rate, origin, range, Some(rms), self.noise_suppression).0))
    }
}

type SegmentNotice = Box<dyn Fn(SegmentEvent) + Send>;
pub type SegmentListener = (u64, Box<dyn Fn(SegmentEvent, &SegmentAudio) + Send>);

impl Recorder {
    /// Starts recording from the microphone with this name, or the Windows default when None,
    /// and fails when that microphone cannot be used: the microphone test checks this one only.
    /// `level` receives the peak of each buffer, from 0 to 1.
    pub fn start(
        microphone: Option<String>,
        current: impl FnOnce() -> bool + Send + 'static,
        level: impl Fn(f32) + Send + 'static,
    ) -> Result<Self, String> {
        // Stop/close requests drop the Recorder without joining its device worker. A rapid
        // restart must wait for the native stream itself, not just the old Recorder handle.
        static DEVICE: meter_lease::Device = meter_lease::Device::new();
        Self::start_capture(move || {
            let lease = DEVICE.acquire(Duration::from_secs(1))
                .ok_or("上一輪麥克風測試仍在釋放裝置，請稍後再試。")?;
            if !current() { return Err(INTERRUPTED.into()); }
            let Opened { stream, samples, info, failed } = open(microphone.as_deref(), level)?;
            // Tuple fields are dropped in order: the CPAL stream closes before the lease.
            Ok((Opened { stream: (stream, lease), samples, info, failed }, None))
        }, false, None, || {})
    }

    /// Starts a dictation. When the chosen microphone is unplugged or cannot be opened, the Windows
    /// default records instead and `substitute` says so; the choice itself is left as it is, so the
    /// next dictation goes back to that microphone once it is there again.
    pub fn start_with_segments(
        microphone: Option<String>,
        noise_suppression: bool,
        level: impl Fn(f32) + Send + Sync + 'static,
        segments: Option<SegmentListener>,
        on_failure: impl FnOnce() + Send + 'static,
    ) -> Result<Self, String> {
        // Cancelling drops the Recorder without joining its worker, so the old stream can still be closing when
        // the next dictation starts. The next one waits up to a second for it to close, then opens regardless.
        static DEVICE: meter_lease::Device = meter_lease::Device::new();
        Self::start_capture(move || leased(&DEVICE, Duration::from_secs(1), || open_or_default(microphone.as_deref(), level)), noise_suppression, segments, on_failure)
    }

    /// What the user is told when the chosen microphone gave way to the default.
    pub fn substitute(&self) -> Option<&str> {
        self.substitute.as_deref()
    }

    pub fn info(&self) -> &CaptureInfo {
        &self.info
    }

    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }

    fn start_capture<Stream>(
        open: impl FnOnce() -> Result<(Opened<Stream>, Option<String>), String> + Send + 'static,
        noise_suppression: bool,
        segments: Option<SegmentListener>,
        on_failure: impl FnOnce() + Send + 'static,
    ) -> Result<Self, String> {
        let (stop, stopped) = mpsc::channel::<()>();
        let (ready, started) = mpsc::channel();
        let worker = thread::spawn(move || -> Result<FinishedCapture, String> {
            // The stream is not Send, so the thread that opens it also owns and closes it.
            let (Opened { stream, samples, info, failed }, substitute) = match open() {
                Ok(parts) => parts,
                Err(reason) => {
                    let _ = ready.send(Err(reason.clone()));
                    return Err(reason);
                }
            };
            let rate = info.rate;
            let _ = ready.send(Ok((info, substitute, failed.clone())));
            let mut reader = segments.map(|(recording_id, notify)| {
                let audio = SegmentAudio { samples: samples.clone(), rate, noise_suppression };
                SegmentReader::new(rate, recording_id, Box::new(move |event| notify(event, &audio)))
            });
            while !failed.load(Ordering::Relaxed) {
                match stopped.recv_timeout(Duration::from_millis(20)) {
                    Ok(()) => break,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return Err(INTERRUPTED.into()),
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
                if let Some(current) = reader.take() {
                    let end = samples.lock().map_err(|_| DAMAGED.to_string())?.len();
                    reader = Some(current.read(&samples, end)?);
                }
            }
            drop(stream);
            let failed = failed.load(Ordering::Relaxed);
            if failed {
                on_failure();
            }
            let end = samples.lock().map_err(|_| DAMAGED.to_string())?.len();
            if let Some(reader) = reader {
                reader.finish(&samples, end)?;
            }
            let captured = samples.lock().map_err(|_| DAMAGED.to_string())?;
            Ok(encode_recording(&captured[..end], rate, failed, noise_suppression))
        });
        match started.recv() {
            Ok(Ok((info, substitute, failed))) => Ok(Self { stop, worker, info, substitute, failed }),
            Ok(Err(reason)) => Err(reason),
            Err(_) => Err("無法啟動錄音".into()),
        }
    }

    /// Signal the capture owner at the stop gesture, independently of recognition setup.
    pub fn request_stop(&self) {
        let _ = self.stop.send(());
    }

    /// Stops recording and returns the WAV and measurements, even when the clip is too short.
    pub fn finish(self) -> Result<FinishedCapture, String> {
        self.request_stop();
        self.worker.join().map_err(|_| INTERRUPTED.to_string())?
    }
}

/// Opens a dictation's stream once the previous dictation's stream has closed, and holds the device until
/// this one's stream closes too. Tuple fields are dropped in order: the stream closes before the lease.
/// A stream that takes longer than `wait` to close, as a USB microphone that has just woken can, never stops the
/// next dictation: it opens anyway, as it did before there was a lease, and the wait is noted for a report.
fn leased<Stream>(
    device: &'static meter_lease::Device,
    wait: Duration,
    open: impl FnOnce() -> Result<(Opened<Stream>, Option<String>), String>,
) -> Result<(Opened<(Stream, Option<meter_lease::Lease<'static>>)>, Option<String>), String> {
    let lease = device.acquire(wait);
    if lease.is_none() {
        crate::report::note(format!("上一輪錄音的麥克風 {} ms 內沒有關閉，仍開始這一輪", wait.as_millis()));
    }
    let (Opened { stream, samples, info, failed }, substitute) = open()?;
    Ok((Opened { stream: (stream, lease), samples, info, failed }, substitute))
}

struct SegmentReader {
    segmenter: Segmenter,
    recording_id: u64,
    sequence: usize,
    cursor: usize,
    notify: SegmentNotice,
}

impl SegmentReader {
    fn new(rate: u32, recording_id: u64, notify: SegmentNotice) -> Self {
        Self { segmenter: Segmenter::new(rate), recording_id, sequence: 0, cursor: 0, notify }
    }

    fn read(mut self, samples: &Mutex<Vec<f32>>, end: usize) -> Result<Self, String> {
        while self.cursor < end {
            let next = (self.cursor + 8192).min(end);
            let batch = samples.lock().map_err(|_| DAMAGED.to_string())?[self.cursor..next].to_vec();
            self.cursor = next;
            let had_gap = self.segmenter.incomplete();
            let (segmenter, segments) = self.segmenter.push(&batch);
            self.segmenter = segmenter;
            if !had_gap && self.segmenter.incomplete() {
                (self.notify)(SegmentEvent::Incomplete);
            }
            for range in segments {
                self.send(range);
            }
        }
        Ok(self)
    }

    fn send(&mut self, range: std::ops::Range<usize>) {
        self.sequence += 1;
        (self.notify)(SegmentEvent::Ready(Segment {
            recording_id: self.recording_id,
            sequence: self.sequence,
            start: range.start,
            end: range.end,
        }));
    }

    fn finish(self, samples: &Mutex<Vec<f32>>, end: usize) -> Result<(), String> {
        let Self { segmenter, recording_id, sequence, notify, .. } = self.read(samples, end)?;
        let had_gap = segmenter.incomplete();
        let (tail, incomplete) = segmenter.finish();
        if incomplete && !had_gap {
            notify(SegmentEvent::Incomplete);
        }
        if let Some(range) = tail {
            notify(SegmentEvent::Ready(Segment {
                recording_id, sequence: sequence + 1, start: range.start, end: range.end,
            }));
        }
        Ok(())
    }
}

fn encode_recording(samples: &[f32], rate: u32, failed: bool, noise_suppression: bool) -> FinishedCapture {
    let speech = sound(samples, rate);
    let measured = speech.map_or(samples, |(start, end)| &samples[start..end]);
    let (peak, rms) = levels(measured);
    // A finite floor keeps silent and empty recordings numeric in the report.
    let dbfs = |value: f64| (20.0 * value.max(1e-6).log10()).round() as i32;
    let millis = |len: usize| (len as u64 * 1000 / u64::from(rate)) as usize;
    let too_short = shorter_than_word(measured.len(), rate);
    let reason = if failed && (speech.is_none() || too_short) {
        Some(MICROPHONE_LOST_EMPTY)
    } else if too_short {
        Some(TOO_SHORT)
    } else {
        None
    };
    let kept = if reason.is_some() { &[][..] } else { trim_with_sound(samples, rate, speech) };
    let (wav, gain_db) = match reason {
        Some(reason) => (Err(reason.into()), 0),
        None => {
            let (wav, gain_db) = encode(kept, rate, speech.map(|_| rms), noise_suppression);
            (Ok(wav), gain_db)
        }
    };
    FinishedCapture {
        levels: CaptureLevels {
            captured_ms: millis(samples.len()),
            kept_ms: millis(kept.len()),
            peak_dbfs: dbfs(peak),
            rms_dbfs: dbfs(rms),
            gain_db,
            speech_detected: speech.is_some(),
        },
        failed,
        noise_suppression,
        wav,
    }
}

struct Opened<Stream = cpal::Stream> {
    stream: Stream,
    samples: Arc<Mutex<Vec<f32>>>,
    info: CaptureInfo,
    failed: Arc<AtomicBool>,
}

/// The names of the microphones Windows can record from right now.
pub fn microphones() -> Vec<String> {
    cpal::default_host().input_devices().map(|devices| devices.filter_map(|device| device.name().ok()).collect()).unwrap_or_default()
}

fn open(microphone: Option<&str>, level: impl Fn(f32) + Send + 'static) -> Result<Opened, String> {
    let host = cpal::default_host();
    let device = match microphone {
        Some(name) => find(&host, name).ok_or_else(|| missing(name))?,
        None => host.default_input_device().ok_or("找不到麥克風")?,
    };
    open_device(&device, level)
}

/// Opens the chosen microphone, or the system default when the chosen one is not there or will not open.
fn open_or_default(microphone: Option<&str>, level: impl Fn(f32) + Send + Sync + 'static) -> Result<(Opened, Option<String>), String> {
    let Some(name) = microphone else {
        return open(None, level).map(|opened| (opened, None));
    };
    let level = Arc::new(level);
    let host = cpal::default_host();
    let shared = level.clone();
    let default = host.default_input_device();
    chosen_or_default(
        name,
        || find(&host, name).ok_or_else(|| missing(name)).and_then(|device| open_device(&device, move |peak| (*shared)(peak))),
        default.as_ref().and_then(|device| device.name().ok()),
        || default.as_ref().ok_or_else(String::new).and_then(|device| open_device(device, move |peak| (*level)(peak))),
    )
}

/// Tries the chosen microphone, then the default one unless it is the same microphone. A failure of the
/// default is reported as the chosen microphone's, since that is the one the user asked for.
fn chosen_or_default<T>(
    chosen: &str,
    open_chosen: impl FnOnce() -> Result<T, String>,
    default: Option<String>,
    open_default: impl FnOnce() -> Result<T, String>,
) -> Result<(T, Option<String>), String> {
    let reason = match open_chosen() {
        Ok(opened) => return Ok((opened, None)),
        Err(reason) => reason,
    };
    let Some(used) = default.filter(|used| used != chosen) else { return Err(reason) };
    let opened = open_default().map_err(|_| reason)?;
    Ok((opened, Some(substitute_note(chosen, &used))))
}

fn find(host: &cpal::Host, name: &str) -> Option<cpal::Device> {
    host.input_devices().ok()?.find(|device| device.name().is_ok_and(|found| found == name))
}

fn missing(name: &str) -> String {
    format!("{name}未連接，請開語音設定")
}

fn substitute_note(wanted: &str, used: &str) -> String {
    format!("{wanted}目前不能用，改用 {} 預設的{used}", crate::sys::SYSTEM)
}

pub fn low_rate_note(rate: u32) -> Option<String> {
    (rate <= 16_000).then(|| {
        let khz = f64::from(rate) / 1000.0;
        format!("這支麥克風目前是通話音質（{khz} kHz），辨識可能較不準。可改用電腦或 USB 麥克風")
    })
}

fn open_device(device: &cpal::Device, level: impl Fn(f32) + Send + 'static) -> Result<Opened, String> {
    let config = device.default_input_config().map_err(|_| "無法讀取麥克風格式")?;
    let info = CaptureInfo {
        name: device.name().unwrap_or_else(|_| "未知".into()),
        rate: config.sample_rate().0,
        channels: config.channels(),
        format: config.sample_format(),
    };
    let channels = usize::from(info.channels.max(1));
    let samples = Arc::new(Mutex::new(Vec::<f32>::new()));
    let sink = samples.clone();
    let limit = info.rate as usize * LONGEST_SECONDS;
    let failed = Arc::new(AtomicBool::new(false));
    let failure = failed.clone();
    // Mixes each frame down to mono and reports how loud the buffer was.
    let keep = move |frames: &mut dyn Iterator<Item = f32>| {
        let Ok(mut held) = sink.lock() else { return };
        if failure.load(Ordering::Relaxed) {
            return;
        }
        let peak = capture_mono(&mut held, frames, channels, limit);
        drop(held);
        level(peak.min(1.0));
    };
    let failure = failed.clone();
    let mark_failed = move |_: cpal::StreamError| failure.store(true, Ordering::Relaxed);
    let stream = match info.format {
        cpal::SampleFormat::F32 => device.build_input_stream(
            &config.into(),
            move |data: &[f32], _: &cpal::InputCallbackInfo| keep(&mut data.iter().copied()),
            mark_failed,
            None,
        ),
        cpal::SampleFormat::I16 => device.build_input_stream(
            &config.into(),
            move |data: &[i16], _: &cpal::InputCallbackInfo| keep(&mut data.iter().copied().map(pcm::normalized_i16)),
            mark_failed,
            None,
        ),
        cpal::SampleFormat::U16 => device.build_input_stream(
            &config.into(),
            move |data: &[u16], _: &cpal::InputCallbackInfo| keep(&mut data.iter().copied().map(pcm::normalized_u16)),
            mark_failed,
            None,
        ),
        _ => return Err("不支援這支麥克風的取樣格式".into()),
    }
    .map_err(|_| format!("無法開啟麥克風，請確認 {} 的麥克風權限", crate::sys::SYSTEM))?;
    stream.play().map_err(|_| "無法開始錄音")?;
    Ok(Opened { stream, samples, info, failed })
}

fn capture_mono(samples: &mut Vec<f32>, frames: impl Iterator<Item = f32>, channels: usize, limit: usize) -> f32 {
    let mut peak = 0f32;
    for mono in mono_frames(frames, channels) {
        peak = peak.max(mono.abs());
        if samples.len() < limit {
            samples.push(mono);
        }
    }
    peak
}

/// Where the sound starts and ends, in samples, to the nearest 20 ms. None when nothing stands out.
fn sound(samples: &[f32], rate: u32) -> Option<(usize, usize)> {
    let window = sound_window(rate);
    let loudest = samples.iter().fold(0f32, |peak, sample| peak.max(sample.abs()));
    // Speech stands well above the room; the floor keeps a silent recording from being cut to nothing.
    let threshold = sound_threshold(loudest);
    let speaking = |chunk: &[f32]| chunk.iter().any(|sample| sample.abs() > threshold);
    let chunks = samples.chunks(window);
    let (first, last) = (chunks.clone().position(speaking)?, chunks.clone().rposition(speaking)?);
    Some((first * window, ((last + 1) * window).min(samples.len())))
}

fn sound_window(rate: u32) -> usize {
    (rate as usize / 50).max(1)
}

fn sound_threshold(loudest: f32) -> f32 {
    (loudest * 0.08).max(0.004)
}

const TOO_SHORT: &str = "錄音太短，請再說一次";

/// Sound shorter than this is a key press, a click or a cough, not a word. A single spoken
/// syllable such as 「好」 runs longer, so it still goes through.
const SHORTEST_SOUND_MS: usize = 200;

/// Whether there is too little here to be worth recognising: a brush of the shortcut, or one brief
/// noise in an otherwise quiet recording. Recognisers tend to make words up from such clips.
/// A longer recording in which nothing stands out is not judged here; the recogniser answers with no text.
fn too_short(samples: &[f32], rate: u32, speech: Option<(usize, usize)>) -> bool {
    let length = speech.map_or(samples.len(), |(start, end)| end - start);
    shorter_than_word(length, rate)
}

fn shorter_than_word(length: usize, rate: u32) -> bool {
    length < (u64::from(rate) * SHORTEST_SOUND_MS as u64 / 1000) as usize
}

/// Drops the silence before and after speech, keeping a quarter second on each side.
/// Less audio means a smaller upload and a faster answer; a recording with no clear speech is left whole.
#[cfg(test)]
fn trim(samples: &[f32], rate: u32) -> &[f32] {
    trim_with_sound(samples, rate, sound(samples, rate))
}

fn trim_with_sound(samples: &[f32], rate: u32, speech: Option<(usize, usize)>) -> &[f32] {
    &samples[trim_range(samples.len(), rate, speech)]
}

fn trim_range(len: usize, rate: u32, speech: Option<(usize, usize)>) -> Range<usize> {
    let Some((first, last)) = speech else { return 0..len };
    let margin = rate as usize / 4;
    let start = first.saturating_sub(margin);
    let end = (last + margin).min(len);
    if end - start < rate as usize * 3 / 10 { 0..len } else { start..end }
}

fn levels(samples: &[f32]) -> (f64, f64) {
    let (peak, squares) = samples.iter().fold((0.0f64, 0.0), |(peak, squares), &sample| {
        let value = f64::from(sample);
        (peak.max(value.abs()), squares + value * value)
    });
    (peak, (squares / samples.len().max(1) as f64).sqrt())
}

fn encode(samples: &[f32], rate: u32, speech_rms: Option<f64>, noise_suppression: bool) -> (Vec<u8>, i32) {
    encode_span(samples, rate, 0, 0..samples.len(), speech_rms, noise_suppression)
}

fn encode_span(
    samples: &[f32], rate: u32, origin: usize, range: Range<usize>,
    speech_rms: Option<f64>, noise_suppression: bool,
) -> (Vec<u8>, i32) {
    if noise_suppression {
        let cleaned = denoise::suppress(&resample_span(samples, rate, origin, range));
        encode_with_gain(&cleaned, TARGET_RATE, 0, 0..cleaned.len(), speech_rms)
    } else {
        encode_with_gain(samples, rate, origin, range, speech_rms)
    }
}

fn encode_with_gain(samples: &[f32], rate: u32, origin: usize, range: Range<usize>, speech_rms: Option<f64>) -> (Vec<u8>, i32) {
    let Some(rms) = speech_rms else { return (wav(&resample_span(samples, rate, origin, range)), 0) };
    let gain = (0.1 / rms).clamp(1.0, 10.0);
    let mut gained = if gain > 1.0 {
        Cow::Owned(samples.iter().map(|&sample| (f64::from(sample) * gain) as f32).collect())
    } else {
        Cow::Borrowed(samples)
    };
    // FIR padding is not part of this segment's level decision.
    if exceeds_peak_limit(&gained[range.start - origin..range.end - origin]) {
        limit_peaks(gained.to_mut());
    }
    let mut output = resample_span(&gained, rate, origin, range);
    // The anti-aliasing filter can overshoot its input peaks.
    if rate > TARGET_RATE && exceeds_peak_limit(&output) {
        limit_peaks(output.to_mut());
    }
    (wav(&output), (20.0 * gain.log10()).round() as i32)
}

const PEAK_LIMIT: f32 = 0.891_250_9; // -1 dBFS

fn exceeds_peak_limit(samples: &[f32]) -> bool {
    samples.iter().any(|sample| sample.abs() > PEAK_LIMIT)
}

fn limit_peaks(samples: &mut [f32]) {
    const KNEE: f32 = 0.8;
    let headroom = PEAK_LIMIT - KNEE;
    for sample in samples {
        let excess = sample.abs() - KNEE;
        if excess > 0.0 {
            *sample = (PEAK_LIMIT - headroom / (1.0 + excess / headroom)).copysign(*sample);
        }
    }
}

#[cfg(test)]
fn resample(samples: &[f32], rate: u32) -> Cow<'_, [f32]> {
    resample_span(samples, rate, 0, 0..samples.len())
}

fn wav(samples: &[f32]) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&TARGET_RATE.to_le_bytes());
    out.extend_from_slice(&(TARGET_RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for sample in samples {
        out.extend_from_slice(&s16le(*sample));
    }
    out
}

// Ten minutes at 48 kHz in stereo PCM16 fits both limits. The independent mono
// budget also bounds the extra gain buffer when a low-width or high-rate file expands.
const MAX_IMPORT_BYTES: usize = 128 * 1024 * 1024;
const MAX_MONO_SAMPLES: usize = MAX_IMPORT_BYTES / size_of::<f32>();
const IMPORT_SIZE: &str = "WAV 音檔超過 128 MiB，請分段匯入";
const IMPORT_MONO: &str = "WAV 解碼後的音訊太大，請分段匯入";
const IMPORT_DURATION: &str = "WAV 音檔超過 10 分鐘，請分段匯入";

/// Both file entry points use the same budgets, before invoking any recogniser.
pub fn import_wav(path: &Path, noise_suppression: bool) -> Result<Vec<u8>, String> {
    let unreadable = |_| "無法讀取這個音檔".to_string();
    // Check the path before open (e.g. a named pipe is not a WAV file) and
    // use the opened regular file's length, not a potentially stale path stat.
    if !std::fs::metadata(path).map_err(unreadable)?.is_file() {
        return Err("請選擇一般 WAV 檔案".into());
    }
    let file = std::fs::File::open(path).map_err(unreadable)?;
    let meta = file.metadata().map_err(unreadable)?;
    if !meta.is_file() {
        return Err("請選擇一般 WAV 檔案".into());
    }
    let bytes = read_import(file, meta.len())?;
    normalise(&bytes, noise_suppression)
}

fn read_import(mut reader: impl Read, reported_len: u64) -> Result<Vec<u8>, String> {
    let len = usize::try_from(reported_len).ok().filter(|&n| n <= MAX_IMPORT_BYTES)
        .ok_or(IMPORT_SIZE)?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).map_err(|_| "讀取音檔時記憶體不足")?;
    bytes.resize(len, 0);
    // Read at most len + one probe byte, even if the file grows. Do not
    // silently transcribe a prefix or reserve another buffer to detect EOF.
    let changed = "讀取時音檔不完整或已變動，請重新選取";
    reader.read_exact(&mut bytes).map_err(|_| changed)?;
    match reader.read_exact(&mut [0]) {
        Err(e) if e.kind() == ErrorKind::UnexpectedEof => Ok(bytes),
        Ok(()) => Err(changed.into()),
        Err(_) => Err("無法讀取這個音檔".into()),
    }
}

/// Check the actual input frames and the worst-case resampled output *before* allocating mono,
/// gain, denoise or PCM output. Budget full input, never just its trimmed speech span.
fn import_frame_budget(frames: usize, rate: u32) -> Result<(), &'static str> {
    if frames > MAX_MONO_SAMPLES {
        return Err(IMPORT_MONO);
    }
    let source = frames as u64;
    let duration_limit = u64::from(rate) * LONGEST_SECONDS as u64;
    if source > duration_limit {
        return Err(IMPORT_DURATION);
    }
    // With a nonzero rate and this duration bound, resample produces at most
    // LONGEST_SECONDS * TARGET_RATE samples (19,200,044 bytes as PCM16 WAV).
    Ok(())
}

/// Turns any PCM or float WAV file into the 16 kHz mono form the recognisers expect.
pub fn normalise(file: &[u8], noise_suppression: bool) -> Result<Vec<u8>, String> {
    let unreadable = || "無法讀取這個 WAV 音檔".to_string();
    if file.len() > MAX_IMPORT_BYTES { return Err(IMPORT_SIZE.into()); }
    if file.len() < 12 || &file[0..4] != b"RIFF" || &file[8..12] != b"WAVE" {
        return Err(unreadable());
    }
    let (mut format, mut data) = (None, None);
    let mut at = 12;
    while at + 8 <= file.len() {
        let size = u32::from_le_bytes(file[at + 4..at + 8].try_into().unwrap()) as usize;
        let start = at + 8;
        let end = start.checked_add(size).filter(|&end| end <= file.len()).ok_or_else(unreadable)?;
        let body = &file[start..end];
        match &file[at..at + 4] {
            b"fmt " if body.len() >= 16 => format = Some(body),
            b"data" => data = Some(body),
            _ => {}
        }
        at = end + (size & 1);
    }
    let (format, data) = (format.ok_or_else(unreadable)?, data.ok_or_else(unreadable)?);
    let word = |at: usize| u16::from_le_bytes([format[at], format[at + 1]]);
    let mut kind = word(0);
    let channels = usize::from(word(2));
    let rate = u32::from_le_bytes(format[4..8].try_into().unwrap());
    let bits = word(14);
    if kind == 0xFFFE && format.len() >= 26 {
        kind = word(24); // extensible files name the real format in a sub-type
    }
    let width = usize::from(bits / 8);
    let sample = |bytes: &[u8]| -> Option<f32> {
        Some(match (kind, bits) {
            (1, 8) => (f32::from(bytes[0]) - 128.0) / 128.0,
            (1, 16) => f32::from(i16::from_le_bytes([bytes[0], bytes[1]])) / 32768.0,
            (1, 24) => (i32::from_le_bytes([0, bytes[0], bytes[1], bytes[2]]) >> 8) as f32 / 8_388_608.0,
            (1, 32) => i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f32 / 2_147_483_648.0,
            (3, 32) => f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            _ => return None,
        })
    };
    if channels == 0 || rate == 0 || width == 0 || sample(&[0; 4]).is_none() {
        return Err("不支援這個 WAV 的格式，請轉成 PCM".into());
    }
    let frame_bytes = width * channels; // Supported widths <= 4, channels is a u16.
    if data.len() % frame_bytes != 0 { return Err(unreadable()); }
    import_frame_budget(data.len() / frame_bytes, rate)?;
    let mono: Vec<f32> = data
        .chunks_exact(frame_bytes)
        .map(|frame| frame.chunks_exact(width).filter_map(&sample).sum::<f32>() / channels as f32)
        .collect();
    if mono.is_empty() {
        return Err("這個音檔沒有聲音".into());
    }
    let speech = sound(&mono, rate);
    if too_short(&mono, rate, speech) {
        return Err(TOO_SHORT.into());
    }
    let rms = speech.map(|(start, end)| levels(&mono[start..end]).1);
    Ok(encode(&mono, rate, rms, noise_suppression).0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_input<Stream>(stream: Stream, samples: Arc<Mutex<Vec<f32>>>, rate: u32) -> Opened<Stream> {
        Opened {
            stream,
            samples,
            info: CaptureInfo { name: "測試麥克風".into(), rate, channels: 2, format: cpal::SampleFormat::I16 },
            failed: Arc::new(AtomicBool::new(false)),
        }
    }

    #[test]
    fn reports_input_format_and_measures_speech_without_trim_margins() {
        let rate = 16_000;
        let mut samples = vec![0.001; rate as usize * 2];
        samples.extend(std::iter::repeat_n(0.5, rate as usize / 2));
        samples.extend(std::iter::repeat_n(-0.25, rate as usize / 2));
        samples.resize(rate as usize * 6, 0.001);
        let recorder = Recorder::start_capture(
            move || Ok((test_input((), Arc::new(Mutex::new(samples)), rate), None)),
            false,
            None,
            || {},
        ).unwrap();
        let info = recorder.info();
        assert_eq!((&*info.name, info.rate, info.channels, info.format), ("測試麥克風", 16_000, 2, cpal::SampleFormat::I16));
        let capture = recorder.finish().unwrap();
        assert_eq!(capture.levels, CaptureLevels {
            captured_ms: 6000, kept_ms: 1500, peak_dbfs: -6, rms_dbfs: -8, gain_db: 0, speech_detected: true,
        });
        assert_eq!(capture.wav.unwrap().len(), 44 + 24_000 * 2);
    }

    #[test]
    fn a_disconnect_keeps_speech_but_reports_an_error_for_silence_or_a_click() {
        let speech = vec![0.25; 4000];
        let saved = encode_recording(&speech, 16_000, true, false);
        assert!(saved.failed);
        assert_eq!(saved.wav, Ok(wav(&speech)));
        assert_eq!(saved.levels.kept_ms, 250);

        let mut click = vec![0.0; 16_000];
        click[8_000] = 0.5;
        for unusable in [&[][..], &vec![0.0; 16_000], &click] {
            let failed = encode_recording(unusable, 16_000, true, false);
            assert_eq!(failed.wav, Err("麥克風在錄音中斷線，沒有可辨識的內容".into()));
            assert_eq!(failed.levels.kept_ms, 0);
        }
        let silent = encode_recording(&[0.001; 16_000], 16_000, false, false);
        assert_eq!(silent.levels, CaptureLevels {
            captured_ms: 1000, kept_ms: 1000, peak_dbfs: -60, rms_dbfs: -60, gain_db: 0, speech_detected: false,
        });
        assert!(silent.wav.is_ok());
    }

    fn pcm_samples(wav: &[u8]) -> Vec<f32> {
        wav[44..].chunks_exact(2).map(|sample| {
            f32::from(i16::from_le_bytes([sample[0], sample[1]])) / 32767.0
        }).collect()
    }

    #[test]
    fn quiet_speech_uses_up_to_twenty_db_of_gain() {
        for (input, gain_db, expected_rms) in [
            (0.008, 20, 0.08),
            (0.01, 20, 0.1),
            (10f32.powf(-26.0 / 20.0), 6, 0.1),
        ] {
            let speech: Vec<_> = [input, -input].into_iter().cycle().take(16_000).collect();
            let capture = encode_recording(&speech, 16_000, false, false);
            assert!(capture.levels.speech_detected);
            assert_eq!(capture.levels.gain_db, gain_db);
            let (_, rms) = levels(&pcm_samples(&capture.wav.unwrap()));
            assert!((rms - expected_rms).abs() < 0.000_04, "RMS was {rms}");
        }
    }

    #[test]
    fn loud_speech_and_silence_only_keep_their_levels() {
        for (sample, speech_detected) in [(0.5, true), (0.0, false), (0.001, false)] {
            let samples = vec![sample; 16_000];
            let capture = encode_recording(&samples, 16_000, false, false);
            assert_eq!(capture.levels.speech_detected, speech_detected);
            assert_eq!(capture.levels.gain_db, 0);
            assert_eq!(capture.wav.unwrap(), wav(&samples));
        }
    }

    #[test]
    fn a_loud_transient_is_limited_when_quiet_speech_gets_gain() {
        for rate in [16_000, 48_000] {
            let mut samples = vec![0.08; rate as usize];
            samples[rate as usize / 2..rate as usize / 2 + 24].fill(-0.95);
            let capture = encode_recording(&samples, rate, false, false);
            assert!(capture.levels.gain_db > 0);
            let output = pcm_samples(&capture.wav.unwrap());
            let (peak, _) = levels(&output);
            assert!((0.8..=10f64.powf(-1.0 / 20.0)).contains(&peak), "peak was {peak}");
            assert!((output[100] - 0.1).abs() < 0.01);
        }
    }

    #[test]
    fn adjacent_encoded_segments_preserve_sample_phase_and_duration() {
        for rate in [44_100, 48_000] {
            let input: Vec<f32> = (0..12_037)
                .map(|i| 0.25 + 0.17 * (i as f32 * 0.19).sin())
                .collect();
            let audio = SegmentAudio { samples: Arc::new(Mutex::new(input.clone())), rate, noise_suppression: false };
            let cuts = [0, 1600, 3201, 4037, 7771, input.len()];
            let whole = wav(&resample(&input, rate));
            let mut joined = Vec::new();
            for pair in cuts.windows(2) {
                let encoded = audio.encode(pair[0]..pair[1]).unwrap();
                joined.extend_from_slice(&encoded[44..]);
            }
            assert_eq!(joined.len(), whole.len() - 44, "{rate} Hz: inaccurate split sample count");
            assert!(joined == whole[44..], "{rate} Hz: changed phase or FIR context at a seam");
        }
    }

    #[test]
    fn mature_segment_output_does_not_change_as_capture_grows() {
        for rate in [8_000, 16_000, 44_100, 48_000] {
            let input: Vec<f32> = (0..17_271)
                .map(|i| 0.25 + 0.17 * (i as f32 * 0.19).sin())
                .collect();
            let range = 1811..8477;
            let prefix = range.end + 128;
            let audio = SegmentAudio {
                samples: Arc::new(Mutex::new(input[..prefix].to_vec())),
                rate,
                noise_suppression: false,
            };
            let (snapshot, origin, span) = audio.snapshot(range.start, Some(range.end)).unwrap();
            assert!(origin > 0, "{rate} Hz: copied earlier recording");
            assert_eq!(span, range);
            assert!(snapshot.len() <= range.len() + 256);
            let first = audio.encode(range.clone()).unwrap();
            audio.samples.lock().unwrap().extend_from_slice(&input[prefix..]);
            assert!(first == audio.encode(range).unwrap(), "{rate} Hz: mature output changed");
        }
    }

    #[test]
    fn a_peak_outside_filter_support_does_not_limit_the_segment() {
        let rate = 48_000;
        let range = 60..6060;
        let samples = Arc::new(Mutex::new(vec![0.85; 6120]));
        let audio = SegmentAudio { samples: samples.clone(), rate, noise_suppression: false };
        let expected = audio.encode(range.clone()).unwrap();
        // It is in the snapshot's padding, but earlier than the first output's
        // FIR support (60 - 36). It must not alter any sample of the segment.
        samples.lock().unwrap()[22] = 1.0;
        assert!(audio.encode(range).unwrap() == expected);
    }

    #[test]
    fn fallback_tail_keeps_its_absolute_sample_boundary() {
        for rate in [44_100, 48_000] {
            let input: Vec<f32> = (0..24_037)
                .map(|i| 0.25 + 0.17 * (i as f32 * 0.19).sin())
                .collect();
            let start = 3201;
            let audio = SegmentAudio { samples: Arc::new(Mutex::new(input.clone())), rate, noise_suppression: false };
            let full = wav(&resample(&input, rate));
            let expected = &full[44 + (start * TARGET_RATE as usize / rate as usize) * 2..];
            let tail = audio.encode_from(start).unwrap().unwrap();
            assert_eq!(tail.len() - 44, expected.len(), "{rate} Hz: wrong tail sample count");
            assert!(tail[44..] == *expected, "{rate} Hz: shifted or replayed tail");
        }
    }

    #[test]
    fn segments_and_wav_files_use_their_own_speech_level() {
        let quiet = vec![0.02; 16_000];
        let mut samples = vec![0.5; 16_000];
        samples.extend_from_slice(&quiet);
        let audio = SegmentAudio { samples: Arc::new(Mutex::new(samples)), rate: 16_000, noise_suppression: false };
        let expected = wav(&[0.1; 16_000]);
        assert_eq!(audio.encode(16_000..32_000).unwrap(), expected);
        assert_eq!(audio.encode_from(16_000).unwrap().unwrap(), expected);
        assert_eq!(normalise(&wav(&quiet), false).unwrap(), expected);
    }

    #[test]
    fn disabled_noise_suppression_encodes_the_same_wav_as_gain_alone() {
        for rate in [8_000, 16_000, 44_100, 48_000, 96_000] {
            let samples: Vec<_> = (0..rate + 137)
                .map(|i| 0.06 * (i as f32 * 0.71).sin())
                .collect();
            let rms = Some(levels(&samples).1);
            assert_eq!(encode(&samples, rate, rms, false), encode_with_gain(&samples, rate, 0, 0..samples.len(), rms));
        }
    }

    #[test]
    fn noise_suppression_reduces_background_energy_without_changing_duration() {
        let mut seed = 23u32;
        for rate in [8_000, 16_000, 44_100, 48_000, 96_000] {
            let samples: Vec<_> = (0..rate + 137).map(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = ((seed >> 8) as f32 / 8_388_608.0 - 1.0) * 0.006;
                let t = i as f32 / rate as f32;
                let voice = if (0.3..0.7).contains(&t) {
                    0.2 * (std::f32::consts::TAU * 330.0 * t).sin()
                } else {
                    0.0
                };
                voice + noise
            }).collect();
            let audio = SegmentAudio { samples: Arc::new(Mutex::new(samples.clone())), rate, noise_suppression: false };
            let enabled = SegmentAudio { noise_suppression: true, ..audio.clone() };
            let range = 0..samples.len();
            let before = audio.encode(range.clone()).unwrap();
            let after = enabled.encode(range).unwrap();
            assert_eq!(after.len(), before.len(), "{rate} Hz");
            let before_pcm = pcm_samples(&before);
            let after_pcm = pcm_samples(&after);
            for noise_only in [1600..4000, 12_000..14_400] {
                let energy = |pcm: &[f32]| pcm[noise_only.clone()].iter().map(|sample| sample * sample).sum::<f32>();
                assert!(energy(&after_pcm) < energy(&before_pcm) / 4.0, "{rate} Hz, {noise_only:?}: {} vs {}", energy(&after_pcm), energy(&before_pcm));
            }
            assert!(levels(&after_pcm[6400..9600]).1 > 0.01, "{rate} Hz: lost the test tone");

            let raw_capture = encode_recording(&samples, rate, false, false);
            let clean_capture = encode_recording(&samples, rate, false, true);
            assert!(!raw_capture.noise_suppression && clean_capture.noise_suppression);
            assert_eq!(clean_capture.levels, raw_capture.levels);
            let raw_wav = raw_capture.wav.unwrap();
            let clean_wav = clean_capture.wav.unwrap();
            assert_eq!(clean_wav.len(), raw_wav.len());
            assert_ne!(clean_wav, raw_wav);
            assert_eq!(enabled.encode_from(0).unwrap().unwrap(), clean_wav);

            let import = wav(&resample(&samples, rate));
            let original = normalise(&import, false).unwrap();
            let cleaned = normalise(&import, true).unwrap();
            assert_eq!(cleaned.len(), original.len());
            assert_ne!(cleaned, original);
        }
    }

    #[test]
    fn noise_suppression_preserves_samples_at_both_ends() {
        let mut samples = vec![0.0; 16_137];
        let last = samples.len() - 1;
        samples[0] = 0.5;
        samples[last] = -0.5;
        let (original, _) = encode(&samples, TARGET_RATE, None, false);
        let (cleaned, _) = encode(&samples, TARGET_RATE, None, true);
        let original = pcm_samples(&original);
        let cleaned = pcm_samples(&cleaned);
        assert_eq!(cleaned.len(), original.len());
        for (actual, expected) in cleaned.iter().zip(&original) {
            assert!((actual - expected).abs() <= 1.0 / 32767.0);
        }
    }

    #[test]
    fn low_rate_microphone_note_reports_the_actual_rate() {
        for (rate, khz) in [(8_000, "8"), (11_025, "11.025"), (16_000, "16")] {
            assert_eq!(low_rate_note(rate), Some(format!(
                "這支麥克風目前是通話音質（{khz} kHz），辨識可能較不準。可改用電腦或 USB 麥克風"
            )));
        }
        for rate in [16_001, 44_100, 48_000] {
            assert_eq!(low_rate_note(rate), None);
        }
    }

    struct TestMicrophone(Sender<()>);

    impl Drop for TestMicrophone {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }

    #[test]
    fn a_cancelled_dictation_closes_its_stream_before_the_next_one_opens() {
        static DEVICE: meter_lease::Device = meter_lease::Device::new();
        struct SlowClose(mpsc::Sender<&'static str>);
        impl Drop for SlowClose {
            fn drop(&mut self) {
                std::thread::sleep(Duration::from_millis(150));
                let _ = self.0.send("closed");
            }
        }
        let (events, order) = mpsc::channel();
        let first_closed = events.clone();
        let first = Recorder::start_capture(
            move || leased(&DEVICE, Duration::from_secs(1), || Ok((test_input(SlowClose(first_closed), Arc::new(Mutex::new(vec![0.25; 4000])), 16_000), None))),
            false, None, || {},
        ).unwrap();
        // Cancelling drops the recorder without joining its worker, as release_round does.
        drop(first);
        let opened = events.clone();
        let second = Recorder::start_capture(
            move || leased(&DEVICE, Duration::from_secs(1), || {
                let _ = opened.send("opened");
                Ok((test_input((), Arc::new(Mutex::new(vec![0.25; 4000])), 16_000), None))
            }),
            false, None, || {},
        ).unwrap();
        assert_eq!(order.recv_timeout(Duration::from_secs(3)), Ok("closed"));
        assert_eq!(order.recv_timeout(Duration::from_secs(3)), Ok("opened"));
        assert!(second.finish().unwrap().wav.is_ok());
        // Once the second has closed too, a third opens at once.
        assert!(DEVICE.acquire(Duration::ZERO).is_some());
    }

    #[test]
    fn a_stream_slower_to_close_than_the_wait_does_not_stop_the_next_dictation() {
        static DEVICE: meter_lease::Device = meter_lease::Device::new();
        struct VerySlowClose;
        impl Drop for VerySlowClose {
            fn drop(&mut self) { std::thread::sleep(Duration::from_millis(600)); }
        }
        let first = Recorder::start_capture(
            move || leased(&DEVICE, Duration::from_millis(100), || Ok((test_input(VerySlowClose, Arc::new(Mutex::new(vec![0.25; 4000])), 16_000), None))),
            false, None, || {},
        ).unwrap();
        drop(first);
        let second = Recorder::start_capture(
            move || leased(&DEVICE, Duration::from_millis(100), || Ok((test_input((), Arc::new(Mutex::new(vec![0.25; 4000])), 16_000), None))),
            false, None, || {},
        );
        assert!(second.unwrap().finish().unwrap().wav.is_ok());
    }

    #[test]
    fn requesting_stop_releases_capture_while_the_recognition_caller_is_still_busy() {
        let (closed, released) = mpsc::channel();
        let recorder = Recorder::start_capture(
            move || Ok((test_input(TestMicrophone(closed), Arc::new(Mutex::new(vec![0.25; 4000])), 16_000), None)),
            false, None, || {},
        ).unwrap();
        recorder.request_stop();
        // The recognition worker has not called finish() yet.
        assert_eq!(released.recv_timeout(Duration::from_secs(2)), Ok(()));
        assert!(recorder.finish().unwrap().wav.is_ok());
    }

    #[test]
    fn finishing_a_short_capture_releases_the_microphone_before_draining_its_tail() {
        let (closed, released) = mpsc::channel();
        let (tail_seen, tail) = mpsc::channel();
        let (complete, completion) = mpsc::channel();
        let recorder = Recorder::start_capture(
            move || Ok((test_input(TestMicrophone(closed), Arc::new(Mutex::new(vec![0.25; 4000])), 16_000), None)),
            false,
            Some((1, Box::new(move |event, _| {
                if let SegmentEvent::Ready(segment) = event {
                    tail_seen.send(segment).unwrap();
                    completion.recv_timeout(Duration::from_secs(2)).unwrap();
                }
            }))),
            || {},
        ).unwrap();

        assert_eq!(released.try_recv(), Err(mpsc::TryRecvError::Empty));
        let finished = thread::spawn(move || recorder.finish());
        let segment = tail.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!((segment.recording_id, segment.sequence, segment.end), (1, 1, 4000));
        assert_eq!(released.try_recv(), Ok(()), "capture must be closed while the tail is still pending");
        complete.send(()).unwrap();
        assert!(finished.join().unwrap().unwrap().wav.is_ok());
        assert!(tail.try_recv().is_err(), "the final segment must not be repeated");
    }

    #[test]
    fn cancelling_a_short_capture_releases_the_microphone_without_draining() {
        let (closed, released) = mpsc::channel();
        let (notice, notified) = mpsc::channel();
        let recorder = Recorder::start_capture(
            move || Ok((test_input(TestMicrophone(closed), Arc::new(Mutex::new(vec![0.25; 4000])), 16_000), None)),
            false,
            Some((1, Box::new(move |event, _| { let _ = notice.send(event); }))),
            || {},
        ).unwrap();

        assert_eq!(released.try_recv(), Err(mpsc::TryRecvError::Empty));
        drop(recorder);
        assert_eq!(released.recv_timeout(Duration::from_secs(2)), Ok(()));
        assert!(matches!(notified.recv_timeout(Duration::from_secs(2)), Err(mpsc::RecvTimeoutError::Disconnected)));
    }

    #[test]
    fn stream_failure_closes_capture_before_requesting_recognition() {
        let (closed, stream_closed) = mpsc::channel();
        let (notify, notified) = mpsc::channel();
        let speech = vec![0.25; 4000];
        let opened_samples = Arc::new(Mutex::new(speech.clone()));
        let recorder = Recorder::start_capture(
            move || Ok((test_input(TestMicrophone(closed), opened_samples, 16_000), None)),
            false,
            None,
            move || {
                stream_closed.try_recv().unwrap();
                notify.send(()).unwrap();
            },
        ).unwrap();
        recorder.failed.store(true, Ordering::Relaxed);
        notified.recv_timeout(Duration::from_secs(2)).unwrap();
        let capture = recorder.finish().unwrap();
        assert!(capture.failed);
        assert_eq!(capture.wav, Ok(wav(&speech)));
    }

    #[test]
    fn a_missing_microphone_gives_way_to_the_default_and_says_which() {
        let opened = chosen_or_default("Bose 耳麥", || Err::<u8, _>(missing("Bose 耳麥")), Some("Realtek 麥克風".into()), || Ok(2));
        assert_eq!(opened, Ok((2, Some(substitute_note("Bose 耳麥", "Realtek 麥克風")))));
        assert!(substitute_note("Bose 耳麥", "Realtek 麥克風").contains("Realtek 麥克風"));
    }

    #[test]
    fn the_chosen_microphone_is_used_whenever_it_opens() {
        let opened = chosen_or_default("Bose 耳麥", || Ok(1u8), Some("Realtek 麥克風".into()), || panic!("the default was opened"));
        assert_eq!(opened, Ok((1, None)));
    }

    #[test]
    fn without_another_microphone_the_chosen_ones_problem_is_reported() {
        let none = chosen_or_default("Bose 耳麥", || Err::<u8, _>(missing("Bose 耳麥")), None, || Ok(2));
        assert_eq!(none, Err(missing("Bose 耳麥")));
        let same = chosen_or_default("Bose 耳麥", || Err::<u8, _>("無法開始錄音".into()), Some("Bose 耳麥".into()), || Ok(2));
        assert_eq!(same, Err("無法開始錄音".to_string()));
        let broken = chosen_or_default("Bose 耳麥", || Err::<u8, _>(missing("Bose 耳麥")), Some("Realtek 麥克風".into()), || Err("無法開始錄音".into()));
        assert_eq!(broken, Err(missing("Bose 耳麥")));
    }

    #[test]
    fn positions_arrive_during_capture_and_at_finish_without_changing_the_wav() {
        struct TailOnStop(Arc<Mutex<Vec<f32>>>, Vec<f32>);
        impl Drop for TailOnStop {
            fn drop(&mut self) {
                self.0.lock().unwrap().extend(&self.1);
            }
        }

        let rate = 44_100;
        let frame = rate as usize / 100;
        let mut input = vec![0.0; 30 * frame];
        input.extend(std::iter::repeat_n(-0.5, 20 * frame));
        input.resize(110 * frame, 0.0);
        let open = || {
            let samples = Arc::new(Mutex::new(input.clone()));
            move || Ok((test_input(TailOnStop(samples.clone(), vec![0.25; 21 * frame]), samples, rate), None))
        };
        let (send, received) = mpsc::channel();
        let listener: SegmentListener = (19, Box::new(move |event, audio| {
            let SegmentEvent::Ready(segment) = event else { panic!("unexpected gap") };
            let wav = audio.encode(segment.start..segment.end).unwrap();
            send.send((segment, wav)).unwrap();
        }));
        let recorder = Recorder::start_capture(open(), false, Some(listener), || {}).unwrap();
        let first = received.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(first.0, Segment { recording_id: 19, sequence: 1, start: 5 * frame, end: 75 * frame });
        assert_eq!(first.1, wav(&resample(&input[5 * frame..75 * frame], rate)));
        assert_eq!(received.try_recv(), Err(mpsc::TryRecvError::Empty));

        let segmented = recorder.finish().unwrap().wav;
        assert_eq!(received.try_recv().unwrap().0, Segment { recording_id: 19, sequence: 2, start: 85 * frame, end: 131 * frame });
        assert_eq!(received.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        let full = Recorder::start_capture(open(), false, None, || {}).unwrap().finish().unwrap().wav;
        input.extend(std::iter::repeat_n(0.25, 21 * frame));
        assert_eq!(full, Ok(wav(&resample(trim(&input, rate), rate))));
        assert_eq!(segmented, full);

        let brief = move || Ok((test_input((), Arc::new(Mutex::new(vec![0.5; 18 * frame])), rate), None));
        let listener: SegmentListener = (20, Box::new(|event, _| {
            assert!(matches!(event, SegmentEvent::Incomplete));
        }));
        for option in [None, Some(listener)] {
            let result = Recorder::start_capture(brief, false, option, || {}).unwrap().finish().unwrap().wav;
            assert_eq!(result, Err(TOO_SHORT.to_string()));
        }
    }

    #[test]
    fn the_last_segment_stops_at_the_capture_limit() {
        let rate = 1_000u32;
        let limit = rate as usize * LONGEST_SECONDS;
        let mut input = Vec::new();
        capture_mono(&mut input, std::iter::repeat_n(0.0, limit - 250), 1, limit);
        assert_eq!(capture_mono(&mut input, std::iter::repeat_n(-0.5, 400), 1, limit), 0.5);
        assert_eq!(input.len(), 600_000);
        let (send, received) = mpsc::channel();
        let read = SegmentReader::new(rate, 42, Box::new(move |event| {
            let SegmentEvent::Ready(segment) = event else { panic!("unexpected gap") };
            send.send(segment).unwrap();
        }));
        read.finish(&Mutex::new(input), limit).unwrap();
        assert_eq!(received.try_recv().unwrap(), Segment { recording_id: 42, sequence: 1, start: 599_490, end: 600_000 });
        assert_eq!(received.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn silence_around_speech_is_dropped() {
        let rate = 16_000;
        let mut recording = vec![0.001f32; rate as usize * 2];
        recording.extend(std::iter::repeat(0.5).take(rate as usize));
        recording.extend(std::iter::repeat(0.001).take(rate as usize * 3));
        // One second of speech keeps a quarter second on each side.
        assert_eq!(trim(&recording, rate).len(), rate as usize * 3 / 2);
        let quiet = vec![0.0f32; rate as usize];
        assert_eq!(trim(&quiet, rate).len(), quiet.len());
        assert!(trim(&[], rate).is_empty());
    }

    #[test]
    fn a_brief_noise_is_not_sent_but_a_single_word_is() {
        let rate = 16_000usize;
        let too_short = |samples: &[f32]| super::too_short(samples, rate as u32, sound(samples, rate as u32));
        let quiet_then = |milliseconds: usize| {
            let mut recording = vec![0.001f32; rate];
            recording.extend(std::iter::repeat_n(0.5, rate * milliseconds / 1000));
            recording.extend(std::iter::repeat_n(0.001, rate));
            recording
        };
        // A click or a key press.
        assert!(too_short(&quiet_then(60)));
        // One syllable.
        assert!(!too_short(&quiet_then(260)));
        // The shortcut brushed, with nothing said.
        assert!(too_short(&vec![0.001; rate / 10]));
        assert!(too_short(&[]));
        // A long quiet recording is left for the recogniser to answer.
        assert!(!too_short(&vec![0.0; rate * 2]));
    }

    #[test]
    fn wav_import_accepts_a_short_regular_file_without_changing_its_audio() {
        use std::io::Write;
        let dir = std::env::temp_dir();
        let path = dir.join(format!("tingzi-r01-{}-{:?}.wav", std::process::id(), std::thread::current().id()));
        let wav = wav(&vec![0.25; 4_000]);
        std::fs::File::create_new(&path).unwrap().write_all(&wav).unwrap();
        let actual = import_wav(&path, false);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(actual, normalise(&wav, false));
        assert!(import_wav(&dir, false).is_err());
    }

    #[test]
    fn wav_import_reads_only_observed_length_and_one_probe() {
        use std::io::Cursor;
        let data = b"abcdef";
        let mut growing = Cursor::new(data);
        assert_eq!(read_import(Cursor::new(data), 6).unwrap(), data);
        assert!(read_import(Cursor::new(data), 7).is_err());
        assert!(read_import(&mut growing, 2).is_err());
        assert_eq!(growing.position(), 3); // never consumed the remainder
        let mut empty = Cursor::new([]);
        assert_eq!(read_import(&mut empty, MAX_IMPORT_BYTES as u64 + 1).unwrap_err(), IMPORT_SIZE);
        assert_eq!(empty.position(), 0);
    }

    #[test]
    fn wav_import_budgets_check_the_full_input_before_decoding() {
        assert_eq!(import_frame_budget(48_000 * LONGEST_SECONDS, 48_000), Ok(()));
        assert_eq!(import_frame_budget(48_000 * LONGEST_SECONDS + 1, 48_000), Err(IMPORT_DURATION));
        assert_eq!(import_frame_budget(MAX_MONO_SAMPLES + 1, 96_000), Err(IMPORT_MONO));
        // Small fixtures; no large allocation required to exercise the header checks.
        let mut file = wav(&vec![0.25; 4_000]); // a quarter-second syllable stays valid
        assert!(normalise(&file, false).is_ok());
        file[24..28].copy_from_slice(&1u32.to_le_bytes());
        file[28..32].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(normalise(&file, false).unwrap_err(), IMPORT_DURATION);
        file.pop();
        assert!(normalise(&file, false).is_err_and(|s| s.contains("無法讀取")));
    }

    #[test]
    fn other_wav_formats_become_16k_mono() {
        // One second of 8 kHz stereo 16-bit silence.
        let frames = 8_000u32;
        let mut file = Vec::new();
        file.extend_from_slice(b"RIFF");
        file.extend_from_slice(&(36 + frames * 4).to_le_bytes());
        file.extend_from_slice(b"WAVEfmt ");
        file.extend_from_slice(&16u32.to_le_bytes());
        for value in [1u16, 2] {
            file.extend_from_slice(&value.to_le_bytes());
        }
        file.extend_from_slice(&8_000u32.to_le_bytes());
        file.extend_from_slice(&32_000u32.to_le_bytes());
        for value in [4u16, 16] {
            file.extend_from_slice(&value.to_le_bytes());
        }
        file.extend_from_slice(b"data");
        file.extend_from_slice(&(frames * 4).to_le_bytes());
        file.extend(std::iter::repeat(0u8).take(frames as usize * 4));
        let out = normalise(&file, false).unwrap();
        assert_eq!(out.len(), 44 + 16_000 * 2);
        assert_eq!(u32::from_le_bytes(out[24..28].try_into().unwrap()), 16_000);
        assert!(normalise(b"not a wave file", false).is_err());
    }

    #[test]
    fn resampling_keeps_duration() {
        let second: Vec<f32> = (0..48_000).map(|i| (i as f32 / 48_000.0).sin()).collect();
        assert_eq!(resample(&second, 48_000).len(), 16_000);
        assert_eq!(resample(&second[..44_100], 44_100).len(), 16_000);
        assert_eq!(resample(&second, 16_000).len(), 48_000);
    }

    fn tone(rate: u32, frequency: u32) -> Vec<f32> {
        (0..rate).map(|i| {
            let phase = (i * frequency) % rate;
            (std::f32::consts::TAU * phase as f32 / rate as f32).sin() * 0.5
        }).collect()
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32).sqrt()
    }

    #[test]
    fn downsampling_keeps_a_speech_band_tone() {
        for rate in [44_100, 48_000] {
            let input = tone(rate, 1000);
            let output = resample(&input, rate);
            let change = 20.0 * (rms(&output) / rms(&input)).log10();
            assert!(change.abs() < 1.0, "{rate} Hz input: {change} dB");
        }
    }

    #[test]
    fn downsampling_rejects_a_tone_above_the_output_nyquist_frequency() {
        let input = tone(48_000, 12_000);
        let output = resample(&input, 48_000);
        let change = 20.0 * (rms(&output) / rms(&input)).log10();
        assert!(change < -30.0, "{change} dB");
    }

    #[test]
    fn resampling_at_the_target_rate_preserves_each_sample() {
        let input = [0.125, -0.75, 0.0, 0.25];
        let full = resample(&input, 16_000);
        assert!(matches!(full, Cow::Borrowed(_)));
        assert_eq!(full.as_ref(), &input);
        let offset_span = resample_span(&input, 16_000, 100, 101..103);
        assert!(matches!(offset_span, Cow::Borrowed(_)));
        assert_eq!(offset_span.as_ref(), &input[1..3]);
    }

    #[test]
    fn wav_header_describes_the_samples() {
        let bytes = wav(&[0.0, 0.5, -0.5, 1.0]);
        assert_eq!(bytes.len(), 44 + 8);
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 16_000);
        assert_eq!(u32::from_le_bytes(bytes[40..44].try_into().unwrap()), 8);
        assert_eq!(i16::from_le_bytes(bytes[50..52].try_into().unwrap()), 32767);
    }
}

/// Lifecycle acceptance for the SPEC's A4 and T01–T03, T08: every round's capture stream and worker end
/// after stop, cancel or a lost microphone, before the next round needs the device, and no round's
/// sound reaches another round. Run with `-- --nocapture` to see the release times.
#[cfg(test)]
mod lifecycle_acceptance {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::time::Instant;

    const RATE: u32 = 16_000;

    /// Two synthetic utterances that are easy to tell apart: A is three low syllables, B five high ones.
    pub(super) fn synthetic_voice(which: char) -> Vec<f32> {
        let (pitch, syllables) = if which == 'A' { (220.0, 3) } else { (660.0, 5) };
        let rate = RATE as f32;
        let mut samples = vec![0.0; RATE as usize / 5];
        for _ in 0..syllables {
            let length = (0.18 * rate) as usize;
            samples.extend((0..length).map(|i| {
                let t = i as f32 / rate;
                let envelope = (std::f32::consts::PI * i as f32 / length as f32).sin();
                0.4 * envelope * (2.0 * std::f32::consts::PI * pitch * t).sin()
            }));
            samples.extend(std::iter::repeat_n(0.0, (0.07 * rate) as usize));
        }
        samples.extend(std::iter::repeat_n(0.0, RATE as usize / 5));
        samples
    }

    /// Stands for the native stream: counts open streams and says when it was closed.
    struct Stream { open: Arc<AtomicUsize>, closed: Sender<Instant> }
    impl Drop for Stream {
        fn drop(&mut self) {
            self.open.fetch_sub(1, Ordering::SeqCst);
            let _ = self.closed.send(Instant::now());
        }
    }

    /// Owned by the capture worker; dropped when the worker has returned.
    struct WorkerGone(Sender<Instant>);
    impl Drop for WorkerGone {
        fn drop(&mut self) {
            let _ = self.0.send(Instant::now());
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum End { Stop, Cancel, Lost, StopThenAbandon, StopWithSentences }

    #[test]
    fn synthetic_utterances_a_and_b_are_distinguishable_after_encoding() {
        let a = encode_recording(&synthetic_voice('A'), RATE, false, false);
        let b = encode_recording(&synthetic_voice('B'), RATE, false, false);
        assert!(a.levels.speech_detected && b.levels.speech_detected);
        assert_ne!(a.wav.as_ref().unwrap(), b.wav.as_ref().unwrap());
        assert_ne!(a.levels.kept_ms, b.levels.kept_ms);
    }

    #[test]
    fn lifecycle_a4_a_hundred_mixed_rounds_release_the_microphone_and_the_worker() {
        let open = Arc::new(AtomicUsize::new(0));
        let overlaps = Arc::new(AtomicUsize::new(0));
        let mut stream_ms = Vec::new();
        let mut worker_ms = Vec::new();
        let ends = [End::Stop, End::Cancel, End::Lost, End::StopThenAbandon, End::StopWithSentences];
        for round in 0..100u64 {
            let end = ends[round as usize % ends.len()];
            let voice = synthetic_voice(if round % 2 == 0 { 'A' } else { 'B' });
            let expected = encode_recording(&voice, RATE, false, false).wav.unwrap();
            let (closed, stream_closed) = mpsc::channel();
            let (gone, worker_gone) = mpsc::channel();
            let (segment_seen, segments) = mpsc::channel();
            let worker = WorkerGone(gone);
            let counter = open.clone();
            let overlap = overlaps.clone();
            let samples = Arc::new(Mutex::new(voice.clone()));
            let listener: Option<SegmentListener> = matches!(end, End::StopWithSentences).then(|| {
                let notice: Box<dyn Fn(SegmentEvent, &SegmentAudio) + Send> = Box::new(move |event, _| {
                    if let SegmentEvent::Ready(segment) = event { let _ = segment_seen.send(segment.recording_id); }
                });
                (round, notice)
            });
            let recorder = Recorder::start_capture(
                move || {
                    // A stream still open from an earlier round here would be two rounds holding the device.
                    if counter.fetch_add(1, Ordering::SeqCst) != 0 { overlap.fetch_add(1, Ordering::SeqCst); }
                    let input = Opened { stream: Stream { open: counter, closed }, samples, info: CaptureInfo { name: "合成麥克風".into(), rate: RATE, channels: 1, format: cpal::SampleFormat::F32 }, failed: Arc::new(AtomicBool::new(false)) };
                    Ok((input, None))
                },
                false,
                listener,
                move || drop(worker),
            ).expect("each round opens the microphone again");
            let asked = Instant::now();
            match end {
                End::Stop | End::StopWithSentences => {
                    recorder.request_stop();
                    let capture = recorder.finish().unwrap();
                    assert!(!capture.failed, "round {round}");
                    assert_eq!(capture.wav.unwrap(), expected, "round {round} got another round's sound");
                }
                End::Cancel => drop(recorder),
                End::Lost => {
                    recorder.failed.store(true, Ordering::Relaxed);
                    let capture = recorder.finish().unwrap();
                    assert!(capture.failed, "round {round}");
                    let kept = encode_recording(&voice, RATE, true, false).wav.unwrap();
                    assert_eq!(capture.wav.unwrap(), kept, "round {round}: a lost microphone keeps this round's speech");
                }
                End::StopThenAbandon => {
                    recorder.request_stop();
                    drop(recorder);
                }
            }
            let closed_at = stream_closed.recv_timeout(Duration::from_secs(2)).unwrap_or_else(|_| panic!("round {round} ({end:?}) kept the microphone"));
            let gone_at = worker_gone.recv_timeout(Duration::from_secs(2)).unwrap_or_else(|_| panic!("round {round} ({end:?}) left its worker running"));
            stream_ms.push(closed_at.duration_since(asked).as_secs_f64() * 1000.0);
            worker_ms.push(gone_at.duration_since(asked).as_secs_f64() * 1000.0);
            assert_eq!(open.load(Ordering::SeqCst), 0, "round {round} ({end:?})");
            if matches!(end, End::StopWithSentences) {
                let ids: Vec<u64> = segments.try_iter().collect();
                assert!(!ids.is_empty() && ids.iter().all(|id| *id == round), "round {round} sentences carried {ids:?}");
            }
        }
        assert_eq!(overlaps.load(Ordering::SeqCst), 0);
        let summary = |name: &str, times: &mut Vec<f64>| {
            times.sort_by(|a, b| a.partial_cmp(b).unwrap());
            println!("lifecycle-a4 {name}: n={} p50={:.2}ms p95={:.2}ms max={:.2}ms", times.len(), times[times.len() / 2], times[times.len() * 95 / 100], times[times.len() - 1]);
            assert!(times[times.len() - 1] < 1000.0, "{name} took {:.0} ms", times[times.len() - 1]);
        };
        summary("microphone released", &mut stream_ms);
        summary("worker ended", &mut worker_ms);
    }

    #[test]
    fn lifecycle_a4_cancel_then_record_at_once_never_holds_two_streams() {
        // release_round drops the recorder without joining it and toggle opens the next at once. Through the
        // same device lease as start_with_segments, the next stream opens only after the old one closed.
        static DEVICE: meter_lease::Device = meter_lease::Device::new();
        let open = Arc::new(AtomicUsize::new(0));
        let mut most = 0;
        let mut waits = Vec::new();
        let mut previous: Option<Recorder> = None;
        for round in 0..100 {
            let cancelled_at = Instant::now();
            drop(previous.take());
            let counter = open.clone();
            let (closed, _ignored) = mpsc::channel();
            let opened_with = Arc::new(AtomicUsize::new(0));
            let report = opened_with.clone();
            let recorder = Recorder::start_capture(
                move || leased(&DEVICE, Duration::from_secs(1), move || {
                    report.store(counter.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                    Ok((Opened { stream: Stream { open: counter, closed }, samples: Arc::new(Mutex::new(synthetic_voice('A'))), info: CaptureInfo { name: "合成麥克風".into(), rate: RATE, channels: 1, format: cpal::SampleFormat::F32 }, failed: Arc::new(AtomicBool::new(false)) }, None))
                }),
                false, None, || {},
            ).unwrap_or_else(|reason| panic!("round {round}: {reason}"));
            if round > 0 { waits.push(cancelled_at.elapsed().as_secs_f64() * 1000.0); }
            most = most.max(opened_with.load(Ordering::SeqCst));
            previous = Some(recorder);
        }
        drop(previous);
        let deadline = Instant::now() + Duration::from_secs(2);
        while open.load(Ordering::SeqCst) != 0 && Instant::now() < deadline { thread::sleep(Duration::from_millis(5)); }
        assert_eq!(open.load(Ordering::SeqCst), 0, "streams left open after the last round");
        assert_eq!(most, 1, "two rounds held the microphone at once");
        waits.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!("lifecycle-a4 cancel-then-record: next round opened after p50={:.2}ms p95={:.2}ms max={:.2}ms", waits[waits.len() / 2], waits[waits.len() * 95 / 100], waits[waits.len() - 1]);
    }

    /// On a real computer only: `cargo test --release lifecycle_real_microphone -- --ignored --nocapture`.
    /// Opens the default microphone a hundred times the way a dictation does (`open_or_default` behind the
    /// same one-second device lease), ends each round by stopping, cancelling, or stopping and abandoning it,
    /// and starts the next round at once. A watch dropped right after each native stream says when that stream
    /// really closed, so a round whose next one had to open without the lease is seen, and so is whether its
    /// stream closed afterwards. Nothing is recognised, played, saved or copied.
    #[test]
    #[ignore = "needs a real microphone"]
    fn lifecycle_real_microphone_hundred_rounds() {
        static DEVICE: meter_lease::Device = meter_lease::Device::new();
        /// Dropped after the native stream in the same tuple, so it marks when the stream finished closing.
        struct Closed(usize, Sender<(usize, Instant)>, Arc<AtomicUsize>);
        impl Drop for Closed {
            fn drop(&mut self) {
                self.2.fetch_sub(1, Ordering::SeqCst);
                let _ = self.1.send((self.0, Instant::now()));
            }
        }
        let open = Arc::new(AtomicUsize::new(0));
        let (closed, closes) = mpsc::channel();
        let mut ended_at = vec![None; 100];
        let mut opens = Vec::new();
        let mut finishes = Vec::new();
        let mut overlapped = 0;
        let mut previous: Option<Recorder> = None;
        println!("round\tended\topen_ms\topen_while_old_open\tfinish_ms\tcaptured_ms");
        for round in 0..100usize {
            let opening = Instant::now();
            let (watch, counter) = (closed.clone(), open.clone());
            let already_open = Arc::new(AtomicUsize::new(0));
            let seen = already_open.clone();
            let recorder = Recorder::start_capture(
                move || leased(&DEVICE, Duration::from_secs(1), move || {
                    let (Opened { stream, samples, info, failed }, substitute) = open_or_default(None, |_| {})?;
                    seen.store(counter.fetch_add(1, Ordering::SeqCst), Ordering::SeqCst);
                    Ok((Opened { stream: (stream, Closed(round, watch, counter)), samples, info, failed }, substitute))
                }),
                false, None, || {},
            ).unwrap_or_else(|reason| panic!("round {round}: the microphone did not open again: {reason}"));
            let open_ms = opening.elapsed().as_secs_f64() * 1000.0;
            let old_open = already_open.load(Ordering::SeqCst);
            if old_open > 0 { overlapped += 1; }
            opens.push(open_ms);
            drop(previous.take());
            thread::sleep(Duration::from_millis(150 + (round as u64 % 4) * 50));
            let ended = ["stop", "cancel", "stop-abandon", "stop"][round % 4];
            ended_at[round] = Some(Instant::now());
            let (finish_ms, captured) = match ended {
                "stop" => {
                    recorder.request_stop();
                    let capture = recorder.finish().unwrap_or_else(|reason| panic!("round {round}: {reason}"));
                    (ended_at[round].unwrap().elapsed().as_secs_f64() * 1000.0, capture.levels.captured_ms)
                }
                "cancel" => { drop(recorder); (0.0, 0) }
                _ => { recorder.request_stop(); previous = Some(recorder); (0.0, 0) }
            };
            if finish_ms > 0.0 { finishes.push(finish_ms); }
            println!("{round}\t{ended}\t{open_ms:.1}\t{old_open}\t{finish_ms:.1}\t{captured}");
        }
        drop(previous);
        // Every stream must close, including any that was still closing when the next round opened without it.
        let mut close_ms = vec![None; 100];
        let deadline = Instant::now() + Duration::from_secs(15);
        while close_ms.iter().any(Option::is_none) {
            let left = deadline.saturating_duration_since(Instant::now());
            match closes.recv_timeout(left) {
                Ok((round, at)) => close_ms[round] = Some(at.duration_since(ended_at[round].unwrap()).as_secs_f64() * 1000.0),
                Err(_) => break,
            }
        }
        let never: Vec<usize> = (0..100).filter(|round| close_ms[*round].is_none()).collect();
        println!("lifecycle-real streams still open after 15 s: {never:?}; open now {}", open.load(Ordering::SeqCst));
        let mut closing: Vec<f64> = close_ms.iter().flatten().copied().collect();
        let slow: Vec<String> = close_ms.iter().enumerate()
            .filter_map(|(round, ms)| (*ms).filter(|ms| *ms >= 1000.0).map(|ms| format!("{round}:{ms:.0}ms")))
            .collect();
        println!("lifecycle-real streams that took 1 s or more to close: {slow:?}");
        println!("lifecycle-real rounds that opened while an older stream was still open: {overlapped}");
        for (name, times) in [("open", &mut opens), ("finish", &mut finishes), ("stream closed", &mut closing)] {
            times.sort_by(|a, b| a.partial_cmp(b).unwrap());
            println!("lifecycle-real {name}: n={} p50={:.1}ms p95={:.1}ms max={:.1}ms", times.len(), times[times.len() / 2], times[times.len() * 95 / 100], times[times.len() - 1]);
        }
        assert!(never.is_empty(), "streams never closed: {never:?}");
        assert_eq!(open.load(Ordering::SeqCst), 0);
    }
}
