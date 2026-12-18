//! The system monitor's readings on Linux (the core's loop samples with them, `sysmon::spawn`):
//!
//! - CPU: `/proc/stat`'s first line, busy time against all time since the last sample.
//! - Memory: `/proc/meminfo`, in use (`MemTotal` less `MemAvailable`) against all of it.
//! - Network: the byte counters of the hardware network adapters
//!   (`/sys/class/net/<name>/statistics`, those with a `device`: not `lo`, bridges, containers'
//!   or VPNs' virtual ones, which would count traffic twice).
//! - Disk: `/proc/diskstats` of the whole disks (those in `/sys/block` with a `device`): the time
//!   spent doing I/O against the time passed, the average over the disks, and the bytes read and
//!   written per second.
//! - GPU: AMD's driver says how busy the card is and its video memory in `/sys/class/drm`;
//!   NVIDIA's through its own library (NVML, `libnvidia-ml.so.1`, loaded only when the GPU is
//!   switched on and it's installed). Intel's cards say neither without more rights: no value.

use std::path::{Path, PathBuf};
use std::time::Instant;
use trayward_core::sysmon::{self, CPU, DISK, GPU, NET, RAM, Sample, busy_percent};

const SECTOR: f64 = 512.0;

#[derive(Default)]
pub struct Sampler {
    cpu: Option<(u64, u64)>,
    /// When the adapters were last read, and what they had received and sent then.
    net: Option<(Instant, (u64, u64))>,
    /// When the disks were last read, and their counters then.
    disk: Option<(Instant, Disks)>,
    /// The graphics card, looked for once.
    gpu: Option<Option<Gpu>>,
}

impl sysmon::Sampler for Sampler {
    fn sample(&mut self, bits: u8) -> Sample {
        let mut out = Sample::default();
        if bits & CPU != 0 {
            let now = read("/proc/stat").and_then(|s| cpu_times(&s));
            out.cpu = self.cpu.zip(now).and_then(|(a, b)| busy_percent(a, b));
            self.cpu = now;
        }
        if bits & RAM != 0 {
            if let Some((used, total)) = read("/proc/meminfo").and_then(|s| memory(&s)) {
                out.ram = Some((used / total * 100.0) as f32);
                out.ram_bytes = Some((used, total));
            }
        }
        if bits & NET != 0 {
            let now = Instant::now();
            let counters = adapters_traffic(Path::new("/sys/class/net"));
            if let Some((then, (down0, up0))) = self.net {
                let secs = now.duration_since(then).as_secs_f64().max(0.1);
                out.down = Some(counters.0.saturating_sub(down0) as f64 / secs);
                out.up = Some(counters.1.saturating_sub(up0) as f64 / secs);
            }
            self.net = Some((now, counters));
        }
        if bits & DISK != 0 {
            let now = Instant::now();
            let disks = read("/proc/diskstats").map(|s| disks(&s, whole_disk)).unwrap_or_default();
            if let Some((then, before)) = &self.disk {
                let ms = now.duration_since(*then).as_secs_f64() * 1000.0;
                (out.disk, out.disk_read, out.disk_write) = disk_use(before, &disks, ms);
            }
            self.disk = Some((now, disks));
        } else {
            self.disk = None;
        }
        if bits & GPU != 0 {
            if let Some(gpu) = self.gpu.get_or_insert_with(Gpu::find) {
                (out.gpu, out.vram) = gpu.read();
            }
        } else {
            self.gpu = None;
        }
        out
    }
}

fn read(path: impl AsRef<Path>) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// A number in a file of its own (as sysfs keeps its counters).
fn number(path: impl AsRef<Path>) -> Option<u64> {
    read(path)?.trim().parse().ok()
}

/// (idle, total) CPU time of all processors from `/proc/stat`, in clock ticks: idle counts
/// waiting for I/O too; guest time is in user time already.
fn cpu_times(stat: &str) -> Option<(u64, u64)> {
    let line = stat.lines().find(|l| l.starts_with("cpu "))?;
    let times: Vec<u64> = line.split_whitespace().skip(1).take(8).filter_map(|v| v.parse().ok()).collect();
    if times.len() < 4 {
        return None;
    }
    let idle = times.get(3).copied().unwrap_or(0) + times.get(4).copied().unwrap_or(0);
    Some((idle, times.iter().sum()))
}

/// Physical memory in use and in all, in bytes, from `/proc/meminfo`.
fn memory(meminfo: &str) -> Option<(f64, f64)> {
    let kib = |name: &str| -> Option<f64> {
        let line = meminfo.lines().find(|l| l.split(':').next() == Some(name))?;
        line.split_whitespace().nth(1)?.parse::<f64>().ok().map(|v| v * 1024.0)
    };
    let (total, available) = (kib("MemTotal")?, kib("MemAvailable")?);
    (total > 0.0).then(|| ((total - available).max(0.0), total))
}

/// What the hardware adapters under `net` (`/sys/class/net`) have received and sent, in bytes.
fn adapters_traffic(net: &Path) -> (u64, u64) {
    let Ok(entries) = std::fs::read_dir(net) else { return (0, 0) };
    entries
        .flatten()
        .map(|e| e.path())
        // A hardware adapter has a device; virtual ones (lo, bridges, veth, tun) don't.
        .filter(|dir| dir.join("device").exists())
        .fold((0, 0), |(down, up), dir| {
            let stats = dir.join("statistics");
            (down + number(stats.join("rx_bytes")).unwrap_or(0), up + number(stats.join("tx_bytes")).unwrap_or(0))
        })
}

/// Each whole disk's counters: sectors read and written, milliseconds spent doing I/O.
type Disks = Vec<(String, (u64, u64, u64))>;

/// Whether `name` in `/proc/diskstats` is a whole disk (not a partition, a loop device, a
/// device-mapper or RAM disk): one in `/sys/block` with a device.
fn whole_disk(name: &str) -> bool {
    !name.contains('/') && PathBuf::from("/sys/block").join(name).join("device").exists()
}

/// The counters of the disks in `/proc/diskstats` that `whole` takes.
fn disks(diskstats: &str, whole: impl Fn(&str) -> bool) -> Disks {
    diskstats
        .lines()
        .filter_map(|line| {
            // major, minor, name, then the counters: sectors read is the 6th field, sectors
            // written the 10th, the time doing I/O the 13th.
            let f: Vec<&str> = line.split_whitespace().collect();
            let name = *f.get(2)?;
            if !whole(name) {
                return None;
            }
            let n = |i: usize| f.get(i).and_then(|v| v.parse::<u64>().ok());
            Some((name.to_string(), (n(5)?, n(9)?, n(12)?)))
        })
        .collect()
}

/// How busy the disks were between two readings `ms` apart (the average of each disk's share
/// of the time it did I/O), and the bytes read and written per second.
fn disk_use(before: &Disks, now: &Disks, ms: f64) -> (Option<f32>, Option<f64>, Option<f64>) {
    if ms <= 0.0 || now.is_empty() {
        return (None, None, None);
    }
    let (mut busy, mut read, mut written, mut n) = (0.0, 0u64, 0u64, 0u32);
    for (name, (r, w, io)) in now {
        let Some((_, (r0, w0, io0))) = before.iter().find(|(b, _)| b == name) else { continue };
        busy += (io.saturating_sub(*io0) as f64 / ms * 100.0).min(100.0);
        read += r.saturating_sub(*r0);
        written += w.saturating_sub(*w0);
        n += 1;
    }
    if n == 0 {
        return (None, None, None);
    }
    let per_sec = |sectors: u64| sectors as f64 * SECTOR / (ms / 1000.0);
    (Some((busy / f64::from(n)) as f32), Some(per_sec(read)), Some(per_sec(written)))
}

/// The graphics card the monitor reads.
enum Gpu {
    /// AMD's driver: the card's folder in `/sys/class/drm/cardN/device`.
    Amd(PathBuf),
    Nvidia(nvml::Nvml),
}

impl Gpu {
    /// AMD's card with the most video memory, else NVIDIA's through NVML; none for others.
    fn find() -> Option<Gpu> {
        let cards = std::fs::read_dir("/sys/class/drm").ok()?;
        let amd = cards
            .flatten()
            .map(|e| e.path().join("device"))
            .filter(|d| d.join("gpu_busy_percent").exists())
            .max_by_key(|d| number(d.join("mem_info_vram_total")).unwrap_or(0));
        amd.map(Gpu::Amd).or_else(|| nvml::Nvml::load().map(Gpu::Nvidia))
    }

    /// How busy it is, and its video memory in use and in all.
    fn read(&self) -> (Option<f32>, Option<sysmon::Amount>) {
        match self {
            Gpu::Amd(dir) => {
                let busy = number(dir.join("gpu_busy_percent")).map(|v| v.min(100) as f32);
                let used = number(dir.join("mem_info_vram_used"));
                let total = number(dir.join("mem_info_vram_total"));
                (busy, used.map(|u| (u as f64, total.map(|t| t as f64))))
            }
            Gpu::Nvidia(nvml) => nvml.read(),
        }
    }
}

/// NVIDIA's management library, loaded at run time where NVIDIA's driver installed it.
mod nvml {
    use std::ffi::{c_int, c_uint, c_void};
    use trayward_core::os::library::Library;

    type Device = *mut c_void;

    #[repr(C)]
    #[derive(Default)]
    struct Utilization {
        gpu: c_uint,
        memory: c_uint,
    }

    #[repr(C)]
    #[derive(Default)]
    struct Memory {
        total: u64,
        free: u64,
        used: u64,
    }

    type Init = unsafe extern "C" fn() -> c_int;
    type Count = unsafe extern "C" fn(*mut c_uint) -> c_int;
    type ByIndex = unsafe extern "C" fn(c_uint, *mut Device) -> c_int;
    type Rates = unsafe extern "C" fn(Device, *mut Utilization) -> c_int;
    type MemoryInfo = unsafe extern "C" fn(Device, *mut Memory) -> c_int;
    type Shutdown = unsafe extern "C" fn() -> c_int;

    /// NVML, set up, with the card that has the most memory; shut down when dropped.
    pub struct Nvml {
        device: Device,
        rates: Rates,
        memory: MemoryInfo,
        shutdown: Shutdown,
        _lib: Library,
    }

    impl Nvml {
        pub fn load() -> Option<Nvml> {
            let lib = Library::load("libnvidia-ml.so.1")?;
            // SAFETY: each symbol is NVML's function of that name, with the signature its
            // header (nvml.h) gives; they stay valid while `lib` is loaded, which `Nvml` keeps.
            let (init, count, by_index, rates, memory, shutdown) = unsafe {
                (
                    std::mem::transmute::<*const (), Init>(lib.symbol("nvmlInit_v2")?),
                    std::mem::transmute::<*const (), Count>(lib.symbol("nvmlDeviceGetCount_v2")?),
                    std::mem::transmute::<*const (), ByIndex>(lib.symbol("nvmlDeviceGetHandleByIndex_v2")?),
                    std::mem::transmute::<*const (), Rates>(lib.symbol("nvmlDeviceGetUtilizationRates")?),
                    std::mem::transmute::<*const (), MemoryInfo>(lib.symbol("nvmlDeviceGetMemoryInfo")?),
                    std::mem::transmute::<*const (), Shutdown>(lib.symbol("nvmlShutdown")?),
                )
            };
            // SAFETY: NVML's set-up; every other call comes after it succeeded.
            if unsafe { init() } != 0 {
                return None;
            }
            let mut n: c_uint = 0;
            // SAFETY: a valid out-pointer.
            let counted = unsafe { count(&mut n) } == 0;
            let mut best: Option<(Device, u64)> = None;
            for i in 0..if counted { n } else { 0 } {
                let mut device: Device = std::ptr::null_mut();
                let mut m = Memory::default();
                // SAFETY: valid out-pointers; a handle NVML gave is passed back to it.
                let ok = unsafe { by_index(i, &mut device) == 0 && memory(device, &mut m) == 0 };
                if ok && best.is_none_or(|(_, total)| m.total > total) {
                    best = Some((device, m.total));
                }
            }
            let Some((device, _)) = best else {
                // SAFETY: NVML was set up above.
                unsafe { shutdown() };
                return None;
            };
            Some(Nvml { device, rates, memory, shutdown, _lib: lib })
        }

        /// How busy the card is, and its memory in use and in all.
        pub fn read(&self) -> (Option<f32>, Option<trayward_core::sysmon::Amount>) {
            let (mut u, mut m) = (Utilization::default(), Memory::default());
            // SAFETY: the handle NVML gave, and valid out-pointers.
            let busy = (unsafe { (self.rates)(self.device, &mut u) } == 0).then_some(u.gpu.min(100) as f32);
            // SAFETY: as above.
            let vram =
                (unsafe { (self.memory)(self.device, &mut m) } == 0).then_some((m.used as f64, Some(m.total as f64)));
            (busy, vram)
        }
    }

    impl Drop for Nvml {
        fn drop(&mut self) {
            // SAFETY: NVML was set up when this was made; nothing calls it after this.
            unsafe { (self.shutdown)() };
        }
    }

    // SAFETY: NVML's calls are thread-safe (its documentation says so); the sampler uses it from
    // its one thread.
    unsafe impl Send for Nvml {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use trayward_core::sysmon::Sampler as _;

    #[test]
    fn reads_the_cpu_times() {
        let stat = "cpu  100 5 50 800 20 3 2 0 0 0\ncpu0 50 2 25 400 10 1 1 0 0 0\nintr 1 2 3\n";
        assert_eq!(cpu_times(stat), Some((820, 980)));
        assert_eq!(cpu_times("intr 1 2 3\n"), None);
        assert_eq!(cpu_times("cpu  1 2\n"), None);
        // Between two readings: busy against all time.
        let later = "cpu  150 5 100 850 20 3 2 0 0 0\n";
        let busy = busy_percent(cpu_times(stat).unwrap(), cpu_times(later).unwrap());
        assert_eq!(busy, Some(100.0 * 100.0 / 150.0));
    }

    #[test]
    fn reads_the_memory() {
        let info = "MemTotal:       32000000 kB\nMemFree:         1000000 kB\nMemAvailable:   24000000 kB\n";
        assert_eq!(memory(info), Some((8_000_000.0 * 1024.0, 32_000_000.0 * 1024.0)));
        assert_eq!(memory("MemTotal: 0 kB\nMemAvailable: 0 kB\n"), None);
        assert_eq!(memory("MemFree: 1 kB\n"), None);
    }

    #[test]
    fn counts_the_whole_disks_only() {
        let stats = "   8       0 sda 100 0 2000 0 50 0 1000 0 0 300 0\n   8       1 sda1 90 0 1800 0 40 0 900 0 0 250 0\n   7       0 loop0 5 0 10 0 0 0 0 0 0 1 0\n 259       0 nvme0n1 10 0 400 0 5 0 200 0 0 100 0\n";
        let whole = |name: &str| name == "sda" || name == "nvme0n1";
        let before = disks(stats, whole);
        assert_eq!(before, [("sda".into(), (2000, 1000, 300)), ("nvme0n1".into(), (400, 200, 100))]);
        let after = vec![("sda".to_string(), (4000, 1000, 800)), ("nvme0n1".to_string(), (400, 1200, 100))];
        // A second: sda busy half of it, nvme0n1 not at all; 2000 sectors read, 1000 written.
        let (busy, read, written) = disk_use(&before, &after, 1000.0);
        assert_eq!(busy, Some(25.0));
        assert_eq!((read, written), (Some(2000.0 * 512.0), Some(1000.0 * 512.0)));
        // A disk that came meanwhile has nothing to compare with; without time, nothing.
        assert_eq!(disk_use(&Vec::new(), &after, 1000.0), (None, None, None));
        assert_eq!(disk_use(&before, &after, 0.0), (None, None, None));
    }

    #[test]
    fn counts_only_hardware_adapters() {
        let net = std::env::temp_dir().join(format!("trayward-net-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&net);
        let adapter = |name: &str, hardware: bool, rx: u64, tx: u64| {
            let stats = net.join(name).join("statistics");
            std::fs::create_dir_all(&stats).unwrap();
            std::fs::write(stats.join("rx_bytes"), format!("{rx}\n")).unwrap();
            std::fs::write(stats.join("tx_bytes"), format!("{tx}\n")).unwrap();
            if hardware {
                std::fs::create_dir_all(net.join(name).join("device")).unwrap();
            }
        };
        adapter("enp3s0", true, 1000, 200);
        adapter("wlp2s0", true, 500, 50);
        adapter("lo", false, 9999, 9999);
        adapter("docker0", false, 777, 777);
        assert_eq!(adapters_traffic(&net), (1500, 250));
        assert_eq!(adapters_traffic(&net.join("missing")), (0, 0));
        let _ = std::fs::remove_dir_all(&net);
    }

    /// This PC's numbers: the CPU and memory always, the rest where it has them.
    #[test]
    fn samples_this_pc() {
        let mut s = Sampler::default();
        let all = CPU | RAM | GPU | NET | DISK;
        let first = s.sample(all);
        assert!(first.cpu.is_none(), "busy time needs two readings");
        assert!(first.ram.is_some_and(|r| (0.0..=100.0).contains(&r)));
        std::thread::sleep(std::time::Duration::from_millis(200));
        let second = s.sample(all);
        assert!(second.cpu.is_some_and(|c| (0.0..=100.0).contains(&c)), "{second:?}");
        assert!(second.up.is_some() && second.down.is_some());
        // Switched off: what it held is let go.
        let none = s.sample(0);
        assert_eq!(none, Sample::default());
        assert!(s.disk.is_none() && s.gpu.is_none());
    }
}
