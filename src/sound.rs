use std::cell::RefCell;
use std::f32::consts::TAU;
use std::io::BufReader;
use std::path::Path;

use rodio::buffer::SamplesBuffer;
use rodio::{Decoder, OutputStream, Sink, Source};

const SR: u32 = 44_100;

struct Note {
    freq: f32,
    start: f32,
    dur: f32,
    gain: f32,
    decay: f32,
    partials: &'static [(f32, f32)],
}

const SOFT: &[(f32, f32)] = &[(1.0, 1.0), (2.0, 0.35), (3.0, 0.12)];
const BELL: &[(f32, f32)] = &[(1.0, 1.0), (2.76, 0.5), (5.4, 0.25), (8.93, 0.1)];
const PURE: &[(f32, f32)] = &[(1.0, 1.0)];
const BUZZ: &[(f32, f32)] = &[(1.0, 1.0), (3.0, 0.3), (5.0, 0.15)];

fn n(
    freq: f32,
    start: f32,
    dur: f32,
    gain: f32,
    decay: f32,
    partials: &'static [(f32, f32)],
) -> Note {
    Note {
        freq,
        start,
        dur,
        gain,
        decay,
        partials,
    }
}

fn notes(name: &str) -> Option<Vec<Note>> {
    match name {
        "chimes" => Some(vec![
            n(659.25, 0.0, 1.4, 0.9, 3.2, SOFT),
            n(783.99, 0.2, 1.4, 0.9, 3.2, SOFT),
            n(1046.5, 0.4, 1.9, 1.0, 2.8, SOFT),
        ]),
        "bell" => Some(vec![
            n(880.0, 0.0, 2.4, 0.9, 2.0, BELL),
            n(880.0, 0.9, 2.4, 0.6, 2.0, BELL),
        ]),
        "pulse" => Some(vec![
            n(988.0, 0.0, 0.16, 0.8, 0.0, PURE),
            n(988.0, 0.26, 0.16, 0.8, 0.0, PURE),
            n(988.0, 0.52, 0.16, 0.8, 0.0, PURE),
        ]),
        "digital" => Some(vec![
            n(1319.5, 0.0, 0.1, 0.7, 0.0, BUZZ),
            n(987.8, 0.14, 0.1, 0.7, 0.0, BUZZ),
            n(1319.5, 0.28, 0.1, 0.7, 0.0, BUZZ),
            n(987.8, 0.42, 0.1, 0.7, 0.0, BUZZ),
        ]),
        _ => None,
    }
}

fn render(notes: &[Note]) -> Vec<f32> {
    let end = notes.iter().map(|x| x.start + x.dur).fold(0.0f32, f32::max);
    let len = ((end + 0.05) * SR as f32) as usize;
    let mut out = vec![0.0f32; len];
    for nt in notes {
        let s0 = (nt.start * SR as f32) as usize;
        let cnt = (nt.dur * SR as f32) as usize;
        for i in 0..cnt {
            let idx = s0 + i;
            if idx >= len {
                break;
            }
            let t = i as f32 / SR as f32;
            let attack = (t / 0.004).min(1.0);
            let release = ((nt.dur - t) / 0.03).clamp(0.0, 1.0);
            let env = attack * release * (-nt.decay * t).exp();
            let mut v = 0.0;
            for (m, a) in nt.partials {
                v += a * (TAU * nt.freq * m * t).sin();
            }
            out[idx] += v * env * nt.gain;
        }
    }
    let peak = out.iter().fold(0.0f32, |a, b| a.max(b.abs()));
    if peak > 0.0 {
        let g = 0.6 / peak;
        for s in &mut out {
            *s *= g;
        }
    }
    out
}

// Persistent output stream and sink, created on first use and then reused
// for every sound instead of opening a device (and a thread to block in
// `sleep_until_end`) per call. Thread-local because rodio's `OutputStream`
// is not `Send`; every caller here runs on the UI thread.
thread_local! {
    static PLAYBACK: RefCell<Option<(OutputStream, Sink)>> = const { RefCell::new(None) };
}

/// Hard limits for custom sound files. Decoding runs on the UI thread,
/// so an unbounded file would freeze the window and balloon memory
/// (a 500MB WAV is ~GBs as f32 samples). Files over the size cap are
/// refused outright (chimes fallback); decoding stops at the duration
/// cap so a long file costs at most ~60s of samples.
const MAX_SOUND_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SOUND_SECS: usize = 60;

/// Sample budget at SR for the duration cap.
fn sample_budget() -> usize {
    MAX_SOUND_SECS * SR as usize
}

/// Loads an MP3 file with minimp3. Symphonia's MP3 decoder returns zero
/// samples on files with broken Xing headers, so MP3 goes through here.
fn load_mp3(path: &str) -> Option<Vec<f32>> {
    let meta = std::fs::metadata(Path::new(path)).ok()?;
    if meta.len() > MAX_SOUND_BYTES {
        log::warn!(
            "custom sound '{path}' too large ({} bytes); playing chimes",
            meta.len()
        );
        return None;
    }
    let data = std::fs::read(Path::new(path)).ok()?;
    let mut decoder = minimp3::Decoder::new(&data[..]);
    let mut raw: Vec<f32> = Vec::new();
    let mut rate = 0u32;
    let mut channels = 1usize;
    while let Ok(frame) = decoder.next_frame() {
        if rate == 0 {
            rate = frame.sample_rate.max(0) as u32;
            channels = frame.channels.max(1);
        }
        raw.extend(frame.data.iter().map(|s| *s as f32 / 32768.0));
        // Stop at the duration cap instead of decoding the whole file.
        if rate > 0 && raw.len() >= sample_budget() * channels * rate.div_ceil(SR) as usize {
            break;
        }
    }
    if raw.is_empty() || rate == 0 {
        return None;
    }
    Some(downmix_resample(raw, channels, rate))
}

fn downmix_resample(raw: Vec<f32>, channels: usize, in_rate: u32) -> Vec<f32> {
    let mono: Vec<f32> = if channels == 1 {
        raw
    } else {
        raw.chunks(channels)
            .map(|c| c.iter().sum::<f32>() / c.len() as f32)
            .collect()
    };
    if in_rate == SR {
        return mono;
    }
    let ratio = in_rate as f64 / SR as f64;
    let n_out = (mono.len() as f64 / ratio) as usize;
    let mut res = Vec::with_capacity(n_out);
    for i in 0..n_out {
        let pos = i as f64 * ratio;
        let lo = pos.floor() as usize;
        let hi = (lo + 1).min(mono.len() - 1);
        let frac = (pos - lo as f64) as f32;
        res.push(mono[lo] * (1.0 - frac) + mono[hi] * frac);
    }
    res
}

/// Loads a user sound file (`custom:<path>`) as mono samples at `SR`
/// (linear resample from the file's own rate). Returns None on any
/// failure; the caller falls back to a built-in.
fn load_custom(path: &str) -> Option<Vec<f32>> {
    let ext = Path::new(path)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if ext == "mp3" {
        return load_mp3(path).or_else(|| load_via_rodio(path));
    }
    load_via_rodio(path)
}

fn load_via_rodio(path: &str) -> Option<Vec<f32>> {
    let meta = std::fs::metadata(Path::new(path)).ok()?;
    if meta.len() > MAX_SOUND_BYTES {
        log::warn!(
            "custom sound '{path}' too large ({} bytes); playing chimes",
            meta.len()
        );
        return None;
    }
    let file = std::fs::File::open(Path::new(path)).ok()?;
    let decoder = Decoder::new(BufReader::new(file)).ok()?;
    let channels = decoder.channels().max(1) as usize;
    let in_rate = decoder.sample_rate();
    if in_rate == 0 {
        return None;
    }
    // Stop at the duration cap instead of decoding the whole file.
    let cap = sample_budget() * channels * (in_rate as usize).div_ceil(SR as usize);
    let mut out: Vec<f32> = Vec::new();
    for s in decoder.convert_samples::<f32>() {
        out.push(s);
        if out.len() >= cap {
            break;
        }
    }
    if out.is_empty() {
        return None;
    }
    Some(downmix_resample(out, channels, in_rate))
}

/// Stops whatever is currently playing (toast dismissed/snoozed).
pub fn stop() {
    PLAYBACK.with(|slot| {
        if let Some((_, sink)) = slot.borrow().as_ref() {
            sink.stop();
        }
    });
}

/// Plays a sound by name, superseding any sound already playing. Built-in
/// names render synth tones; `custom:<path>` plays the file (falling back
/// to chimes when it cannot be decoded). Unknown names and "silent" do
/// nothing (except the custom fallback).
pub fn play(name: &str) {
    play_capped(name, None);
}

/// Like `play`, but stops after `secs` seconds (dialog preview).
pub fn play_preview(name: &str, secs: f32) {
    play_capped(name, Some(secs));
}

fn play_capped(name: &str, cap_secs: Option<f32>) {
    let samples = if let Some(path) = name.strip_prefix("custom:") {
        match load_custom(path.trim()) {
            Some(s) => s,
            None => {
                log::warn!("custom sound '{path}' unavailable; playing chimes");
                render(&notes("chimes").unwrap_or_default())
            }
        }
    } else {
        let Some(ns) = notes(name) else { return };
        render(&ns)
    };
    let samples = match cap_secs {
        Some(secs) => {
            let cap = (secs * SR as f32) as usize;
            if samples.len() > cap {
                samples[..cap].to_vec()
            } else {
                samples
            }
        }
        None => samples,
    };
    PLAYBACK.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some((_, sink)) = slot.as_ref() {
            // Stop and clear the previous sound before playing the new one.
            // `clear` also pauses the sink, so resume after appending.
            sink.stop();
            sink.clear();
            sink.append(SamplesBuffer::new(1, SR, samples));
            sink.play();
            return;
        }
        let Ok((stream, handle)) = OutputStream::try_default() else {
            log::error!("no audio output device");
            return;
        };
        let Ok(sink) = Sink::try_new(&handle) else {
            log::error!("cannot open audio sink");
            // `stream` drops here, so the next `play` recreates it.
            return;
        };
        sink.append(SamplesBuffer::new(1, SR, samples));
        *slot = Some((stream, sink));
    });
}
