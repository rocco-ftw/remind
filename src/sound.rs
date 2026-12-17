use std::cell::RefCell;
use std::f32::consts::TAU;

use rodio::buffer::SamplesBuffer;
use rodio::{OutputStream, Sink};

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

/// Plays a built-in sound, superseding any sound already playing. Unknown
/// names and "silent" do nothing.
pub fn play(name: &str) {
    let Some(ns) = notes(name) else { return };
    let samples = render(&ns);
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
