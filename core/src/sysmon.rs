//! The optional system monitor's shared part (off by default): CPU, memory, GPU, network and disk
//! use, one sample a second, and how they read. Each app reads its own system (a [`Sampler`]:
//! Windows' counters in the Windows app, `/proc` and `/sys` in the Linux app); the loop that
//! samples only what's switched on, the demo's made-up values and the words are here.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use crate::i18n::{f, t};

/// The values, as bits of the switch shared with the sampler.
pub const CPU: u8 = 1;
pub const RAM: u8 = 2;
pub const GPU: u8 = 4;
pub const NET: u8 = 8;
pub const DISK: u8 = 16;

/// One second's numbers; `None` where a value is off or couldn't be read.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sample {
    /// Percent, 0 to 100.
    pub cpu: Option<f32>,
    pub ram: Option<f32>,
    pub gpu: Option<f32>,
    pub disk: Option<f32>,
    /// Physical memory in use and in all, in bytes.
    pub ram_bytes: Option<(f64, f64)>,
    /// Video memory in use and, when known, the card's size, in bytes.
    pub vram: Option<Amount>,
    /// Bytes per second.
    pub up: Option<f64>,
    pub down: Option<f64>,
    pub disk_read: Option<f64>,
    pub disk_write: Option<f64>,
}

/// Memory in use and, when known, in all, in bytes.
pub type Amount = (f64, Option<f64>);

pub const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

/// Which values are chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Values {
    pub cpu: bool,
    pub ram: bool,
    pub gpu: bool,
    pub net: bool,
    pub disk: bool,
}

impl Values {
    /// The values as bits for the sampler.
    pub fn bits(&self) -> u8 {
        [(self.cpu, CPU), (self.ram, RAM), (self.gpu, GPU), (self.net, NET), (self.disk, DISK)]
            .iter()
            .filter(|(on, _)| *on)
            .fold(0, |bits, (_, bit)| bits | bit)
    }
}

/// The system monitor's switches, as both apps keep them: on or off as a whole, each value, how
/// it shows, and graphs behind them (Windows' widget draws them; Linux's tray has none).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Monitor {
    /// The monitor as a whole; off keeps which values were chosen.
    pub on: bool,
    pub cpu: bool,
    pub ram: bool,
    pub gpu: bool,
    pub net: bool,
    pub disk: bool,
    pub graphs: bool,
    /// Memory in GB instead of percent.
    pub ram_gb: bool,
    /// The GPU's video memory in GB instead of how busy it is.
    pub gpu_memory: bool,
    /// The disks' read and write rates instead of how busy they are.
    pub disk_rates: bool,
}

impl Monitor {
    /// The values sampled, as bits ([`Values::bits`]): none while the monitor is off.
    pub fn bits(&self) -> u8 {
        if self.on { self.chosen() } else { 0 }
    }

    /// The values chosen, as bits, whether the monitor is on or not.
    pub fn chosen(&self) -> u8 {
        self.values().bits()
    }

    /// The values chosen, whether the monitor is on or not.
    pub fn values(&self) -> Values {
        Values { cpu: self.cpu, ram: self.ram, gpu: self.gpu, net: self.net, disk: self.disk }
    }
}

/// An amount of memory, in GB as Task Manager counts them (1024³ bytes):
/// `7.8 GB`, `21.4 GB`, `128 GB`.
pub fn gb(bytes: f64) -> String {
    let g = bytes.max(0.0) / GIB;
    if g >= 99.95 { format!("{g:.0} GB") } else { format!("{g:.1} GB") }
}

/// A rate in a short form: `0 KB/s`, `820 KB/s`, `1.2 MB/s`, `18 MB/s`, `1.1 GB/s`.
pub fn rate(bytes_per_sec: f64) -> String {
    let b = bytes_per_sec.max(0.0);
    if b >= 1e9 {
        format!("{:.1} GB/s", b / 1e9)
    } else if b >= 10e6 {
        format!("{:.0} MB/s", b / 1e6)
    } else if b >= 1e6 {
        format!("{:.1} MB/s", b / 1e6)
    } else {
        format!("{:.0} KB/s", b / 1e3)
    }
}

/// Busy share from two readings of (idle, total) time counters, in percent.
pub fn busy_percent(before: (u64, u64), after: (u64, u64)) -> Option<f32> {
    let total = after.1.checked_sub(before.1).filter(|t| *t > 0)?;
    let idle = after.0.saturating_sub(before.0).min(total);
    Some(((total - idle) as f64 / total as f64 * 100.0) as f32)
}

/// The last second in detail, for a tooltip: each value chosen, with its amount and its share,
/// as (name, what it says).
pub fn rows(v: Values, s: &Sample) -> Vec<(String, String)> {
    let pct = |v: f32| format!("{v:.0} %");
    // A size of nothing (a GPU without memory of its own) has no share: what's used alone.
    let of = |used: f64, size: f64| match size > 0.0 {
        true => f("{0} of {1} · {2}", &[&gb(used), &gb(size), &pct((used / size * 100.0) as f32)]),
        false => gb(used),
    };
    let mut rows = Vec::new();
    if let Some(cpu) = s.cpu.filter(|_| v.cpu) {
        rows.push(("CPU".to_string(), pct(cpu)));
    }
    if let Some((used, size)) = s.ram_bytes.filter(|_| v.ram) {
        rows.push(("RAM".to_string(), of(used, size)));
    }
    if v.gpu {
        if let Some(gpu) = s.gpu {
            rows.push(("GPU".to_string(), f("{0} (busiest engine)", &[&pct(gpu)])));
        }
        match s.vram {
            Some((used, Some(size))) => rows.push((t("Video memory").to_string(), of(used, size))),
            Some((used, None)) => rows.push((t("Video memory").to_string(), gb(used))),
            None => {}
        }
    }
    if let (true, Some(up), Some(down)) = (v.net, s.up, s.down) {
        rows.push((t("Network").to_string(), f("↑ {0} sent · ↓ {1} received", &[&rate(up), &rate(down)])));
    }
    if v.disk {
        let mut parts = Vec::new();
        if let Some(busy) = s.disk {
            parts.push(f("{0} busy", &[&pct(busy)]));
        }
        if let Some(r) = s.disk_read {
            parts.push(f("read {0}", &[&rate(r)]));
        }
        if let Some(w) = s.disk_write {
            parts.push(f("write {0}", &[&rate(w)]));
        }
        if !parts.is_empty() {
            rows.push((t("Disk").to_string(), parts.join(" · ")));
        }
    }
    rows
}

/// What reads a system's numbers: the values in `bits`, once a second. Made anew (`Default`)
/// when everything was switched off, so it lets go of what it held.
pub trait Sampler: Default {
    fn sample(&mut self, bits: u8) -> Sample;
}

/// Starts sampling with `S` on a thread of its own. Values switched on in the returned bits are
/// sampled once a second and handed to `report`; nothing is read while they're all off. The
/// demo's values are made up.
pub fn spawn<S: Sampler + 'static>(report: impl Fn(Sample) + Send + 'static) -> Arc<AtomicU8> {
    let on = Arc::new(AtomicU8::new(0));
    let shared = on.clone();
    std::thread::spawn(move || {
        crate::os::background_thread();
        let mut s = S::default();
        let mut tick = 0;
        loop {
            let bits = shared.load(Ordering::Relaxed);
            if bits == 0 {
                // Release what the sampler holds; start afresh when switched on again.
                s = S::default();
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
            let started = Instant::now();
            let sample = if crate::demo::active() {
                tick += 1;
                made_up(tick, bits)
            } else {
                s.sample(bits)
            };
            report(sample);
            std::thread::sleep(Duration::from_secs(1).saturating_sub(started.elapsed()));
        }
    });
    on
}

/// Smooth made-up values for the demo, the `tick`th second.
pub fn made_up(tick: u32, bits: u8) -> Sample {
    let t = tick as f32;
    let wave = |base: f32, amp: f32, speed: f32| (base + amp * (t * speed).sin()).clamp(0.0, 100.0);
    let on = |bit: u8| bits & bit != 0;
    let ram = on(RAM).then(|| wave(58.0, 2.0, 0.1));
    Sample {
        cpu: on(CPU).then(|| wave(24.0, 14.0, 0.7)),
        ram,
        ram_bytes: ram.map(|r| (f64::from(r) / 100.0 * 32.0 * GIB, 32.0 * GIB)),
        gpu: on(GPU).then(|| wave(31.0, 22.0, 0.4)),
        vram: on(GPU).then(|| (f64::from(wave(30.0, 6.0, 0.2)) / 100.0 * 16.0 * GIB, Some(16.0 * GIB))),
        disk: on(DISK).then(|| wave(6.0, 5.0, 1.3)),
        disk_read: on(DISK).then(|| f64::from(wave(30.0, 28.0, 0.8)) * 60_000.0),
        disk_write: on(DISK).then(|| f64::from(wave(20.0, 18.0, 1.1)) * 25_000.0),
        up: on(NET).then(|| f64::from(wave(40.0, 35.0, 0.9)) * 30_000.0),
        down: on(NET).then(|| f64::from(wave(50.0, 45.0, 0.5)) * 400_000.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{self, Choice};

    #[test]
    fn formats_memory() {
        assert_eq!(gb(7.8 * GIB), "7.8 GB");
        assert_eq!(gb(21.44 * GIB), "21.4 GB");
        assert_eq!(gb(128.0 * GIB), "128 GB");
        assert_eq!(gb(-1.0), "0.0 GB");
    }

    #[test]
    fn the_monitor_samples_what_is_chosen_while_it_is_on() {
        let some = Monitor { cpu: true, net: true, ..Monitor::default() };
        assert_eq!(some.chosen(), CPU | NET);
        assert_eq!(some.bits(), 0, "off: nothing sampled");
        let on = Monitor { on: true, ..some };
        assert_eq!(on.bits(), CPU | NET);
        assert_eq!(on.values(), Values { cpu: true, net: true, ..Values::default() });
        // Kept as JSON (Linux's settings), what's missing as its default.
        let back: Monitor = serde_json::from_str(r#"{"on":true,"ram":true}"#).unwrap();
        assert_eq!(back, Monitor { on: true, ram: true, ..Monitor::default() });
    }

    #[test]
    fn formats_rates() {
        assert_eq!(rate(0.0), "0 KB/s");
        assert_eq!(rate(820_400.0), "820 KB/s");
        assert_eq!(rate(1_234_000.0), "1.2 MB/s");
        assert_eq!(rate(18_400_000.0), "18 MB/s");
        assert_eq!(rate(1_100_000_000.0), "1.1 GB/s");
        assert_eq!(rate(-5.0), "0 KB/s");
    }

    #[test]
    fn computes_busy_time() {
        assert_eq!(busy_percent((100, 1000), (150, 1100)), Some(50.0));
        assert_eq!(busy_percent((100, 1000), (200, 1100)), Some(0.0));
        assert_eq!(busy_percent((100, 1000), (100, 1000)), None);
        assert_eq!(busy_percent((100, 1000), (90, 900)), None);
    }

    /// The demo's values: smooth, in range, only for what's on.
    #[test]
    fn makes_up_values_for_the_demo() {
        for tick in 1..=50 {
            let x = made_up(tick, CPU | RAM | GPU | NET | DISK);
            for v in [x.cpu, x.ram, x.gpu, x.disk] {
                assert!(v.is_some_and(|v| (0.0..=100.0).contains(&v)), "{x:?}");
            }
            assert!(x.ram_bytes.is_some_and(|(used, total)| used <= total));
            assert!(x.vram.is_some_and(|(used, size)| size.is_some_and(|s| used <= s)));
            assert!([x.up, x.down, x.disk_read, x.disk_write].iter().all(|v| v.is_some_and(|v| v >= 0.0)));
        }
        let cpu = made_up(51, CPU);
        assert!(cpu.cpu.is_some() && cpu.ram.is_none() && cpu.vram.is_none() && cpu.up.is_none());
    }

    #[test]
    fn says_each_value_chosen_in_detail() {
        i18n::set(Choice::English);
        let all = Values { cpu: true, ram: true, gpu: true, net: true, disk: true };
        assert_eq!(all.bits(), CPU | RAM | GPU | NET | DISK);
        assert_eq!(Values { ram: true, ..Values::default() }.bits(), RAM);
        let s = Sample {
            cpu: Some(24.4),
            ram_bytes: Some((8.0 * GIB, 32.0 * GIB)),
            gpu: Some(31.0),
            vram: Some((4.0 * GIB, None)),
            up: Some(820_000.0),
            down: Some(1_234_000.0),
            disk: Some(6.0),
            disk_write: Some(500_000.0),
            ..Sample::default()
        };
        let rows = rows(all, &s);
        let said: Vec<(&str, &str)> = rows.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        assert_eq!(
            said,
            [
                ("CPU", "24 %"),
                ("RAM", "8.0 GB of 32.0 GB · 25 %"),
                ("GPU", "31 % (busiest engine)"),
                ("Video memory", "4.0 GB"),
                ("Network", "↑ 820 KB/s sent · ↓ 1.2 MB/s received"),
                ("Disk", "6 % busy · write 500 KB/s"),
            ]
        );
        // Only what's chosen, and only what was read.
        assert!(rows_of(Values { cpu: true, ..Values::default() }, &Sample::default()).is_empty());
        // A size of nothing (a GPU without memory of its own, a RAM reading gone wrong): no share.
        let none = Sample { ram_bytes: Some((GIB, 0.0)), vram: Some((GIB, Some(0.0))), ..Sample::default() };
        let said = rows_of(Values { ram: true, gpu: true, ..Values::default() }, &none);
        assert!(said.iter().all(|(_, said)| said == "1.0 GB"), "{said:?}");
    }

    fn rows_of(v: Values, s: &Sample) -> Vec<(String, String)> {
        rows(v, s)
    }

    /// The loop reads nothing while everything is off, and what's on once a second.
    #[test]
    fn samples_only_what_is_on() {
        #[derive(Default)]
        struct Fake;
        impl Sampler for Fake {
            fn sample(&mut self, bits: u8) -> Sample {
                Sample { ram: (bits & RAM != 0).then_some(50.0), ..Sample::default() }
            }
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let on = spawn::<Fake>(move |sample| {
            let _ = tx.send(sample);
        });
        assert!(rx.recv_timeout(Duration::from_millis(1500)).is_err(), "sampled while off");
        on.store(RAM, Ordering::Relaxed);
        let sample = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(sample.ram.is_some() && sample.cpu.is_none());
        on.store(0, Ordering::Relaxed);
    }
}
