//! Trayward's own sounds, for "a session needs you", "a session is done" and "a session's
//! cache runs out".
//!
//! They are synthesised here, so there are no audio files to ship: soft bell and marimba-like
//! tones made of a few sine partials, each with a short fade-in (no click) and a natural decay
//! (no ringing). They are quiet and short on purpose. "Done" sounds resolve (they land on a home
//! note); "needs you" sounds stay open, like a question or a knock; "cache" sounds fall, like
//! time running out.

use crate::sounds::Kind;
use serde::{Deserialize, Serialize};

/// How loud Trayward's own sounds are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Volume {
    Quiet,
    #[default]
    Medium,
    Loud,
}

/// Each volume with its name.
pub const VOLUMES: [(Volume, &str); 3] = [(Volume::Quiet, "Quiet"), (Volume::Medium, "Medium"), (Volume::Loud, "Loud")];

/// Names of the built-in sounds, numbered 1 to 3, for each kind.
pub fn names(kind: Kind) -> [&'static str; 3] {
    match kind {
        Kind::NeedsYou => ["Knock", "Ping", "Nudge"],
        Kind::Done => ["Chime", "Marimba", "Arpeggio"],
        Kind::Cache => ["Tick-tock", "Falling", "Hourglass"],
    }
}

/// One line about each built-in sound, numbered 1 to 3.
pub fn descriptions(kind: Kind) -> [&'static str; 3] {
    match kind {
        Kind::NeedsYou => ["Two soft taps on wood", "A single gentle bell", "A small step up, like \"hm?\""],
        Kind::Done => ["A bright rising fifth", "Warm marimba, landing home", "A short major chord"],
        Kind::Cache => ["A clock's tick and tock", "A bell stepping down", "Three soft notes running down"],
    }
}

const RATE: u32 = 44_100;

/// A struck note: partials (frequency ratio, level, decay per second).
struct Timbre(&'static [(f32, f32, f32)]);

/// Glass-like bell: clear fundamental, a soft octave, a faint shimmer.
const BELL: Timbre = Timbre(&[(1.0, 1.0, 3.2), (2.0, 0.28, 5.5), (3.01, 0.08, 9.0)]);
/// Marimba: warm fundamental and the characteristic fourth partial, dying quickly.
const MARIMBA: Timbre = Timbre(&[(1.0, 1.0, 5.0), (3.93, 0.22, 16.0), (9.2, 0.04, 30.0)]);
/// Wood block: short and dry, like knocking on a door.
const WOOD: Timbre = Timbre(&[(1.0, 1.0, 26.0), (2.76, 0.45, 40.0), (5.4, 0.15, 60.0)]);

/// A note in a sound: start (s), frequency (Hz), level, timbre.
struct Note(f32, f32, f32, &'static Timbre);

fn notes(kind: Kind, n: u8) -> Vec<Note> {
    match (kind, n) {
        // Two soft taps on wood.
        (Kind::NeedsYou, 1) => vec![Note(0.0, 330.0, 1.0, &WOOD), Note(0.17, 330.0, 0.85, &WOOD)],
        // One gentle bell and a quiet echo of it.
        (Kind::NeedsYou, 2) => vec![Note(0.0, 1174.7, 0.8, &BELL), Note(0.22, 1174.7, 0.25, &BELL)],
        // A small step up that doesn't resolve, like "hm?" (A5 to B5).
        (Kind::NeedsYou, _) => vec![Note(0.0, 880.0, 0.75, &BELL), Note(0.14, 987.8, 0.75, &BELL)],
        // A rising fifth: bright and complete (C5 to G5).
        (Kind::Done, 1) => vec![Note(0.0, 523.3, 0.8, &BELL), Note(0.12, 784.0, 0.8, &BELL)],
        // Marimba resolving from the fifth to the home note (G4 to C5).
        (Kind::Done, 2) => vec![Note(0.0, 392.0, 0.9, &MARIMBA), Note(0.13, 523.3, 1.0, &MARIMBA)],
        // A quick major arpeggio (C5, E5, G5).
        (Kind::Done, _) => {
            vec![Note(0.0, 523.3, 0.7, &BELL), Note(0.09, 659.3, 0.7, &BELL), Note(0.18, 784.0, 0.8, &BELL)]
        }
        // A clock: tick, tock, tick (high, low, high wood).
        (Kind::Cache, 1) => {
            vec![Note(0.0, 660.0, 0.9, &WOOD), Note(0.24, 495.0, 0.9, &WOOD), Note(0.48, 660.0, 0.7, &WOOD)]
        }
        // A bell stepping down a minor third (E5 to C#5).
        (Kind::Cache, 2) => vec![Note(0.0, 659.3, 0.8, &BELL), Note(0.16, 554.4, 0.8, &BELL)],
        // Sand running out: three marimba notes down (G4, E4, C4).
        (Kind::Cache, _) => {
            vec![Note(0.0, 392.0, 0.9, &MARIMBA), Note(0.12, 329.6, 0.9, &MARIMBA), Note(0.24, 261.6, 1.0, &MARIMBA)]
        }
    }
}

fn peak(volume: Volume) -> f32 {
    match volume {
        Volume::Quiet => 0.10,
        Volume::Medium => 0.20,
        Volume::Loud => 0.34,
    }
}

/// Renders a built-in sound as 16-bit mono PCM samples.
fn synthesize(kind: Kind, n: u8, volume: Volume) -> Vec<i16> {
    const ATTACK: f32 = 0.006;
    const LENGTH: f32 = 1.2;
    let notes = notes(kind, n);
    let total = (LENGTH * RATE as f32) as usize;
    let mut mix = vec![0f32; total];
    for Note(start, freq, level, timbre) in &notes {
        let first = (start * RATE as f32) as usize;
        for (i, out) in mix.iter_mut().enumerate().skip(first) {
            let t = (i - first) as f32 / RATE as f32;
            // Raised-cosine fade-in avoids a click at the start.
            let attack = if t < ATTACK { 0.5 - 0.5 * (std::f32::consts::PI * t / ATTACK).cos() } else { 1.0 };
            let mut v = 0.0;
            for &(ratio, amp, decay) in timbre.0 {
                v += amp * (-decay * t).exp() * (std::f32::consts::TAU * freq * ratio * t).sin();
            }
            *out += level * attack * v;
        }
    }
    // Fade the tail to silence and scale to the chosen volume.
    let tail = (0.08 * RATE as f32) as usize;
    for i in 0..tail {
        mix[total - 1 - i] *= i as f32 / tail as f32;
    }
    let max = mix.iter().fold(0f32, |m, v| m.max(v.abs())).max(1e-6);
    let scale = peak(volume) / max;
    mix.iter().map(|v| (v * scale * i16::MAX as f32) as i16).collect()
}

/// Sound `n` (1 to 3) of `kind` as a WAV file.
pub fn sound(kind: Kind, n: u8, volume: Volume) -> Vec<u8> {
    wav(&synthesize(kind, n, volume))
}

/// Wraps samples in a WAV (RIFF) container.
fn wav(samples: &[i16]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes()); // bytes per second
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every kind of sound.
    const KINDS: [Kind; 3] = [Kind::NeedsYou, Kind::Done, Kind::Cache];

    #[test]
    fn sounds_are_short_quiet_and_click_free() {
        for kind in KINDS {
            for n in 1..=3 {
                let s = synthesize(kind, n, Volume::Medium);
                assert_eq!(s.len(), (1.2 * RATE as f32) as usize);
                let max = s.iter().map(|v| i32::from(*v).abs()).max().unwrap();
                // Peak is the medium level, never clipping.
                assert!((f32::from(max as i16) / i16::MAX as f32 - 0.20).abs() < 0.01, "{kind:?} {n}");
                // Starts and ends at silence.
                assert_eq!(s[0], 0);
                assert!(i32::from(*s.last().unwrap()).abs() < 50);
            }
        }
    }

    #[test]
    fn writes_a_valid_wav_header() {
        let w = wav(&[0, 1, -1]);
        assert_eq!(&w[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()), 36 + 6);
        assert_eq!(&w[36..40], b"data");
        assert_eq!(w.len(), 44 + 6);
    }

    #[test]
    fn quiet_is_quieter_than_loud() {
        let max = |v| synthesize(Kind::Done, 1, v).iter().map(|s| i32::from(*s).abs()).max().unwrap();
        assert!(max(Volume::Quiet) < max(Volume::Medium));
        assert!(max(Volume::Medium) < max(Volume::Loud));
    }

    #[test]
    fn every_kind_has_three_named_sounds() {
        for kind in KINDS {
            assert!(names(kind).iter().chain(descriptions(kind).iter()).all(|s| !s.is_empty()));
            assert_eq!(sound(kind, 1, Volume::Quiet).get(..4), Some(&b"RIFF"[..]));
        }
    }
}
