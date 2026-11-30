//! A memory ceiling for the game, so that a game that runs out of memory takes only itself down.
//!
//! On Linux a program started from the launcher shares the launcher's control group, which is
//! often the desktop shell's own (a launcher started from the shell's menu). A game that kept
//! growing filled RAM and swap, the whole machine stalled swapping, and `systemd-oomd` then
//! killed that group: the game, the launcher and the desktop shell with it, which looked like
//! the system crashing.
//!
//! So the game runs in a systemd user scope of its own (`systemd-run --user --scope`), with
//! `MemoryHigh`, `MemoryMax` and `MemorySwapMax` ([`limits`]). The ceiling leaves room for the
//! desktop (2.5 GB) and, with NVIDIA's own driver, 1 GB more for the driver's own use, and is
//! never more than 75% of RAM. (The memory NVIDIA's driver maps for the game, its upload and
//! staging buffers, is counted in the game's scope as the kernel's: 4 GB of the 9.3 GB in the
//! run of 2026-11-29. Holding 3 GB back for it as well left the game too little.) `MemoryHigh` sits a little below it: past it the
//! kernel takes memory back from the game (into swap) before it takes any from the desktop.
//! Swap is a quarter of RAM, a fifth when it is zram (compressed swap held in RAM itself, about
//! 2.5:1 for the game's pages, so the game's swap is RAM too). An eighth (1.9 GB) was full long
//! before the world loaded and the game froze at `MemoryHigh` (2026-11-29). Past those the kernel ends the game alone, while the desktop
//! still has memory left.
//!
//! On a 16 GB PC with an NVIDIA card the game had 70% (10.7 GB) and 3.8 GB of swap: it reached
//! both, the driver and zram took the rest, and systemd-oomd ended the desktop (2026-11-28).
//! Below the ceilings the launcher also watches, every second, how hard memory presses
//! ([`Strain`]) and ends the game well before systemd-oomd would end the desktop. Where there is
//! no systemd user manager (or on Windows) the game runs as before.

use std::ffi::OsString;
use std::sync::atomic::{AtomicU32, Ordering};

pub const GIB: u64 = 1 << 30;

/// The scope a run is put in and its ceilings, in bytes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Guard {
    pub unit: String,
    pub memory_high: u64,
    pub memory_max: u64,
    pub swap_max: u64,
}

/// What the machine has beside the game, as far as the ceilings go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Host {
    /// MemTotal, in bytes.
    pub ram: u64,
    /// NVIDIA's own driver is loaded: some of its memory is counted in no scope.
    pub nvidia: bool,
    /// The swap is zram: what is swapped out stays in RAM, compressed.
    pub zram: bool,
}

/// Memory the desktop and its apps keep.
const DESKTOP: u64 = 5 * GIB / 2;
/// Memory NVIDIA's driver holds outside the game's scope.
const NVIDIA_DRIVER: u64 = GIB;

/// The ceilings for a machine: (high, max, swap). `max` leaves the desktop and the GPU driver
/// their memory and is at most 75% of RAM, at least 2 GB (never more than there is); `high` is
/// 1/16 of it lower (at least half a gigabyte).
pub fn limits(host: Host) -> (u64, u64, u64) {
    let ram = host.ram;
    let reserve = DESKTOP + if host.nvidia { NVIDIA_DRIVER } else { 0 };
    let max = ram.saturating_sub(reserve).min(ram / 4 * 3).max(2 * GIB).min(ram);
    let high = max - (max / 16).max(GIB / 2).min(max / 2);
    let swap = if host.zram { ram / 5 } else { ram / 4 };
    (high, max, swap)
}

/// This machine, read from `/proc` (None when MemTotal cannot be read).
fn host() -> Option<Host> {
    let swaps = std::fs::read_to_string("/proc/swaps").unwrap_or_default();
    Some(Host {
        ram: ram()?,
        nvidia: std::path::Path::new("/proc/driver/nvidia/version").exists(),
        zram: zram_swap(&swaps),
    })
}

/// Whether the active swap is zram only (`/proc/swaps`).
fn zram_swap(swaps: &str) -> bool {
    let devices: Vec<&str> = swaps.lines().skip(1).filter_map(|l| l.split_whitespace().next()).collect();
    !devices.is_empty() && devices.iter().all(|d| d.starts_with("/dev/zram"))
}

/// The machine's memory (MemTotal in `/proc/meminfo`), in bytes.
fn ram() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    parse_mem_total(&info)
}

fn parse_mem_total(info: &str) -> Option<u64> {
    let line = info.lines().find(|l| l.starts_with("MemTotal:"))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib * 1024)
}

/// Proton's trace channels with `PROTON_LOG=1` when nothing sets WINEDEBUG: its default adds
/// `+seh,+unwind,+debugstr`, which under ScarlettPort wrote 1.5 GB in 11 minutes (a line per
/// `QueryWorkingSetEx` and per exception), slowed the game, and filled memory with the file's
/// pages, counted against the game's ceiling.
pub const LIGHT_WINEDEBUG: &str = "+timestamp,+pid,+tid,+threadname,+loaddll,+mscoree";

/// ScarlettPort on a PC with 16 GB of RAM or less: the kept snapshots (256 MB), DirectStorage's
/// staging floor (256 MB) and the read-ahead cap (6 GB, Experimental) cut down, and up to 2 GB of
/// the copies of title memory outside buffers ("windows") in the card's memory the CPU writes
/// through a resizable BAR, with no copy of them in the PC's RAM. In the run of 2026-11-29 the
/// copies went from 0.2 to 2.6 GB as the world loaded, 3.8 GB of RAM shared with the card that
/// NVIDIA's driver pins (unswappable, counted in the game's scope): the game stalled at its
/// ceiling. Without a BAR ScarlettPort keeps the copies in RAM, as before. (A 256 KiB window grid
/// with tails, `SCARLETT_WINDOW_KB=256` and `SCARLETT_WINDOW_TAILS=1`, was tried on 2026-11-29: 7,581
/// copies of 2.8 GB against 4,044 of 2.7 GB, no gain.)
pub const LOW_RAM_SCARLETT: [(&str, &str); 4] = [
    ("SCARLETT_KEEP_SNAPSHOTS_MB", "64"),
    ("SCARLETT_DSTORAGE_STAGING_MB", "128"),
    ("SCARLETT_PREFETCH_MB", "1024"),
    ("SCARLETT_WINDOWS_BAR_MB", "2048"),
    // (`SCARLETT_TEXTURE_ROOM_PERCENT=80` was tried on 2026-11-29: the driver's pinned memory
    // grew to 3-4 GB all the same with the card not full, and the textures stopped at 2 GB
    // with "the card has no room for more": objects stayed untextured. Not set.)
];

/// What a run adds to its environment for memory's sake, given the machine's RAM (None:
/// unknown), whether it is ScarlettPort and the environment so far (the user's included): a
/// light WINEDEBUG under PROTON_LOG, and [`LOW_RAM_SCARLETT`] on 16 GB or less. Nothing the
/// environment already sets.
pub fn run_env(ram: Option<u64>, scarlett: bool, env: &std::collections::BTreeMap<String, String>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let logging = env.get("PROTON_LOG").is_some_and(|v| !v.is_empty() && v != "0");
    if logging && !env.contains_key("WINEDEBUG") {
        out.push(("WINEDEBUG".to_owned(), LIGHT_WINEDEBUG.to_owned()));
    }
    if scarlett && ram.is_some_and(|r| r <= 33 * GIB / 2) {
        out.extend(LOW_RAM_SCARLETT.iter().filter(|(k, _)| !env.contains_key(*k)).map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
    }
    out
}

/// The machine's RAM for [`run_env`]; None in tests.
pub fn ram_for_run() -> Option<u64> {
    if cfg!(test) { None } else { ram() }
}

/// Whether `systemd-run --user --scope` works here (checked once: it needs a user manager).
fn available() -> bool {
    static OK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OK.get_or_init(|| {
        if std::env::var_os("SIXLAUNCHER_NO_MEMORY_GUARD").is_some_and(|v| v == "1") {
            return false;
        }
        let probe: Vec<OsString> =
            ["systemd-run", "--user", "--scope", "--quiet", "--collect", "true"].iter().map(Into::into).collect();
        crate::host::simple(&probe)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}

/// The guard for the next run, or `None` where there is none to be had (not Linux, no user
/// manager, `SIXLAUNCHER_NO_MEMORY_GUARD=1`; and in tests, which start no game).
pub fn plan() -> Option<Guard> {
    if cfg!(test) || !cfg!(target_os = "linux") || !available() {
        return None;
    }
    static RUN: AtomicU32 = AtomicU32::new(0);
    let (memory_high, memory_max, swap_max) = limits(host()?);
    let unit = format!("sixlauncher-game-{}-{}", std::process::id(), RUN.fetch_add(1, Ordering::Relaxed));
    Some(Guard { unit, memory_high, memory_max, swap_max })
}

impl Guard {
    /// `argv` run inside the guard's scope. Not collected when it fails, so that
    /// [`Guard::outcome`] can still ask how it ended.
    pub fn wrap(&self, argv: &[OsString]) -> Vec<OsString> {
        let mut out: Vec<OsString> = vec![
            "systemd-run".into(),
            "--user".into(),
            "--scope".into(),
            "--quiet".into(),
            format!("--unit={}", self.unit).into(),
            "--description=SixLauncher game".into(),
            format!("--property=MemoryHigh={}", self.memory_high).into(),
            format!("--property=MemoryMax={}", self.memory_max).into(),
            format!("--property=MemorySwapMax={}", self.swap_max).into(),
            "--".into(),
        ];
        out.extend(argv.iter().cloned());
        out
    }

    /// The log's line describing the guard.
    pub fn describe(&self) -> String {
        format!(
            "# memory guard: systemd scope {}.scope, at most {} of memory (held back from {}) and {} of swap",
            self.unit,
            gib(self.memory_max),
            gib(self.memory_high),
            gib(self.swap_max)
        )
    }

    /// After the run: whether the scope ended for want of memory (`Result=oom-kill`), and the
    /// scope cleared away. Asks systemd, so call it once the process is gone.
    pub fn outcome(&self) -> bool {
        let unit = format!("{}.scope", self.unit);
        let ask = |args: &[&str]| -> Option<String> {
            let argv: Vec<OsString> = args.iter().map(Into::into).collect();
            let out = crate::host::simple(&argv).stdin(std::process::Stdio::null()).output().ok()?;
            Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
        };
        let result = ask(&["systemctl", "--user", "show", "--property=Result", "--value", &unit]);
        let _ = ask(&["systemctl", "--user", "reset-failed", &unit]);
        result.as_deref() == Some("oom-kill")
    }
}

/// What the scope's control group holds, in bytes: memory, swap, and the peaks of each.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub memory: u64,
    pub swap: u64,
    pub memory_peak: u64,
    pub swap_peak: u64,
}

impl Usage {
    /// The log's line for it.
    pub fn line(&self, max: &Guard) -> String {
        format!(
            "# game memory: {} of {} in memory, {} of {} in swap (peaks {} and {})",
            gib(self.memory),
            gib(max.memory_max),
            gib(self.swap),
            gib(max.swap_max),
            gib(self.memory_peak),
            gib(self.swap_peak)
        )
    }
}

/// The cgroup v2 folder of a control group as systemd names it (`/user.slice/...`).
fn cgroup_dir(group: &str) -> std::path::PathBuf {
    std::path::Path::new("/sys/fs/cgroup").join(group.trim_start_matches('/'))
}

/// One number from a cgroup file, 0 when it cannot be read.
fn read_number(dir: &std::path::Path, file: &str) -> u64 {
    std::fs::read_to_string(dir.join(file)).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0)
}

impl Guard {
    /// The scope's control group folder, once systemd made it (it is made as the run starts).
    pub fn cgroup(&self) -> Option<std::path::PathBuf> {
        let unit = format!("{}.scope", self.unit);
        let argv: Vec<OsString> =
            ["systemctl", "--user", "show", "--property=ControlGroup", "--value", &unit].iter().map(Into::into).collect();
        let out = crate::host::simple(&argv).stdin(std::process::Stdio::null()).output().ok()?;
        let group = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!group.is_empty()).then(|| cgroup_dir(&group)).filter(|d| d.is_dir())
    }
}

/// What the control group in `dir` holds now.
pub fn usage(dir: &std::path::Path) -> Usage {
    Usage {
        memory: read_number(dir, "memory.current"),
        swap: read_number(dir, "memory.swap.current"),
        memory_peak: read_number(dir, "memory.peak"),
        swap_peak: read_number(dir, "memory.swap.peak"),
    }
}

/// Whether a reading is worth a log line after `last`: memory or swap moved by half a gigabyte.
pub fn worth_logging(last: Option<Usage>, now: Usage) -> bool {
    let moved = |a: u64, b: u64| a.abs_diff(b) >= GIB / 2;
    last.is_none_or(|l| moved(l.memory, now.memory) || moved(l.swap, now.swap))
}

/// How hard memory is pressing, beyond the ceilings: the game's stall (the share of the last
/// 10 s in which all its tasks waited for memory, `full avg10` in `memory.pressure`), and the
/// whole machine's memory and swap left (`/proc/meminfo`).
///
/// The ceilings alone did not do: a game below its `MemoryMax`, with the GPU driver's memory
/// (counted in no scope) and the desktop's apps beside it, left the machine without memory, and
/// the kernel then swapped the game in and out without end (zram swap). Nothing went over a
/// ceiling, so nothing was ended, and the whole machine stood still until the player ended it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Strain {
    pub stall: f64,
    /// The whole machine's stall (`full avg10` in `/proc/pressure/memory`): the desktop
    /// standing still too.
    pub system_stall: f64,
    pub available: u64,
    pub ram: u64,
    pub swap_free: u64,
    pub swap_total: u64,
}

/// The game's stall at which it is ended (twice in a row, [`Watch`]): a third of the time
/// waiting for memory is swapping without end, not a game that runs.
const STALL_LIMIT: f64 = 30.0;
/// The whole machine's stall at which the game is ended: the desktop waits for memory a fifth
/// of the time, it no longer answers.
const SYSTEM_STALL_LIMIT: f64 = 20.0;

/// The strain now, for the control group in `dir`.
pub fn strain(dir: &std::path::Path) -> Strain {
    let pressure = std::fs::read_to_string(dir.join("memory.pressure")).unwrap_or_default();
    let system = std::fs::read_to_string("/proc/pressure/memory").unwrap_or_default();
    let info = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    Strain { system_stall: full_avg10(&system), ..parse_strain(&pressure, &info) }
}

/// `full avg10` of a pressure file, 0 when it is not there.
fn full_avg10(pressure: &str) -> f64 {
    pressure
        .lines()
        .find(|l| l.starts_with("full "))
        .and_then(|l| l.split_whitespace().find_map(|w| w.strip_prefix("avg10=")))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.0)
}

fn parse_strain(pressure: &str, info: &str) -> Strain {
    let stall = full_avg10(pressure);
    let kib = |key: &str| -> u64 {
        info.lines()
            .find(|l| l.starts_with(key) && l[key.len()..].starts_with(':'))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse::<u64>().ok())
            .map_or(0, |k| k * 1024)
    };
    Strain {
        stall,
        system_stall: 0.0,
        available: kib("MemAvailable"),
        ram: kib("MemTotal"),
        swap_free: kib("SwapFree"),
        swap_total: kib("SwapTotal"),
    }
}

impl Strain {
    /// Why the game should be ended now, if it should: it stalls on memory, the whole machine
    /// does, or the machine has little memory and swap left. systemd-oomd ends the group with
    /// the most swap once RAM and swap are both 90% used, and that is the desktop's (the game's
    /// swap has a ceiling): so the game goes at a twelfth of RAM and a third of swap left.
    pub fn too_much(&self) -> Option<String> {
        if self.stall >= STALL_LIMIT {
            return Some(format!("it spent {:.0}% of the last 10 seconds waiting for memory", self.stall));
        }
        if self.system_stall >= SYSTEM_STALL_LIMIT {
            return Some(format!("the whole computer spent {:.0}% of the last 10 seconds waiting for memory", self.system_stall));
        }
        // Under a sixteenth of RAM left whatever the swap holds: on zram the system's swap
        // stays mostly free while the game's own share of it is full, and a 16 GB PC sat at
        // 0.94 GB available with NVIDIA's pinned 3.9 GB and nothing ended the game (2026-11-29).
        if self.ram > 0 && self.available < self.ram / 16 {
            return Some(format!("the computer had only {} of memory left", gib(self.available)));
        }
        let low_memory = self.ram > 0 && self.available < self.ram / 12;
        let low_swap = self.swap_free < self.swap_total / 3;
        (low_memory && low_swap).then(|| {
            format!(
                "the computer had only {} of memory and {} of swap left",
                gib(self.available),
                gib(self.swap_free)
            )
        })
    }
}

/// Readings in a row past the limit before the game is ended: one bad reading (a level
/// loading) is let pass.
#[derive(Debug, Default)]
pub struct Watch {
    strikes: u32,
}

impl Watch {
    /// The reason to end the game, once `strain` was too much twice in a row.
    pub fn check(&mut self, strain: &Strain) -> Option<String> {
        match strain.too_much() {
            Some(why) => {
                self.strikes += 1;
                (self.strikes >= 2).then_some(why)
            }
            None => {
                self.strikes = 0;
                None
            }
        }
    }
}

impl Guard {
    /// Ends every process of the scope (Proton's whole tree), at once.
    pub fn kill(&self) {
        let unit = format!("{}.scope", self.unit);
        let argv: Vec<OsString> =
            ["systemctl", "--user", "kill", "--signal=SIGKILL", &unit].iter().map(Into::into).collect();
        let _ = crate::host::simple(&argv).stdin(std::process::Stdio::null()).status();
    }
}

/// Bytes as gigabytes with one decimal, for the log.
pub fn gib(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / GIB as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ceiling_leaves_room_for_the_desktop_and_the_nvidia_driver() {
        let at = |ram, nvidia, zram| limits(Host { ram, nvidia, zram });
        // 32 GB: 75% is less than what the reserve leaves.
        assert_eq!(at(32 * GIB, true, false).1, 32 * GIB / 4 * 3);
        assert_eq!(at(32 * GIB, true, false).2, 8 * GIB);
        // 16 GB with NVIDIA and zram (the PC that froze): 75%, 3.2 GB of swap. At 70% the game
        // sat at MemoryHigh with 2.5 GB of the PC free and was swapped in and out (2026-11-29).
        let (high, max, swap) = at(16 * GIB, true, true);
        assert_eq!(max, 16 * GIB / 4 * 3);
        // 10 GB with NVIDIA: what the desktop and the driver leave (6.5 GB) is under 75%.
        assert_eq!(at(10 * GIB, true, false).1, 10 * GIB - 7 * GIB / 2);
        assert_eq!(swap, 16 * GIB / 5);
        assert!(high < max && max - high >= GIB / 2, "{high} {max}");
        // Without NVIDIA's driver only the desktop is held back.
        assert_eq!(at(16 * GIB, false, false).1, 16 * GIB / 4 * 3);
        assert_eq!(at(8 * GIB, false, false).1, 8 * GIB - 5 * GIB / 2);
        // A small machine still lets the game have 2 GB, never more than there is.
        assert_eq!(at(2 * GIB, true, false).1, 2 * GIB);
        assert!(at(16 * GIB, true, true).1 > at(16 * GIB, false, false).1 - GIB, "the driver holds back little");
        assert_eq!(at(GIB, false, false).1, GIB);
        assert!(at(GIB, false, false).0 < GIB);
    }

    #[test]
    fn a_run_on_16_gb_gets_smaller_caches_and_a_light_proton_log() {
        let env = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        let none = env(&[]);
        assert!(run_env(Some(32 * GIB), true, &none).is_empty());
        let low = run_env(Some(15 * GIB), true, &none);
        assert_eq!(low.len(), LOW_RAM_SCARLETT.len());
        assert!(run_env(Some(15 * GIB), false, &none).is_empty(), "only ScarlettPort");
        let mine = env(&[("SCARLETT_KEEP_SNAPSHOTS_MB", "512"), ("PROTON_LOG", "1")]);
        let out = run_env(Some(15 * GIB), true, &mine);
        assert!(out.iter().all(|(k, _)| k != "SCARLETT_KEEP_SNAPSHOTS_MB"), "the user's value stays");
        assert!(out.contains(&("WINEDEBUG".to_owned(), LIGHT_WINEDEBUG.to_owned())));
        let traced = env(&[("PROTON_LOG", "1"), ("WINEDEBUG", "+seh")]);
        assert!(run_env(None, true, &traced).is_empty(), "a WINEDEBUG of the user's stays");
        assert!(run_env(None, true, &env(&[("PROTON_LOG", "0")])).is_empty());
    }

    #[test]
    fn zram_is_told_from_the_swap_list() {
        let head = "Filename\t\t\t\tType\t\tSize\t\tUsed\t\tPriority\n";
        assert!(zram_swap(&format!("{head}/dev/zram0 partition 16066556 0 100\n")));
        assert!(!zram_swap(&format!("{head}/dev/zram0 partition 1 0 100\n/swapfile file 1 0 -2\n")));
        assert!(!zram_swap(head), "no swap at all");
    }

    #[test]
    fn a_reading_is_logged_when_it_moves_half_a_gigabyte() {
        let at = |memory, swap| Usage { memory, swap, ..Usage::default() };
        assert!(worth_logging(None, at(GIB, 0)), "the first one");
        assert!(!worth_logging(Some(at(GIB, 0)), at(GIB + GIB / 4, 0)));
        assert!(worth_logging(Some(at(GIB, 0)), at(2 * GIB, 0)));
        assert!(worth_logging(Some(at(2 * GIB, 0)), at(GIB, 0)), "falling too");
        assert!(worth_logging(Some(at(GIB, 0)), at(GIB, GIB)), "swap");
    }

    #[test]
    fn usage_is_read_from_the_cgroup_files() {
        let dir = std::env::temp_dir().join(format!("sixlauncher-memguard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (file, v) in [("memory.current", "1073741824\n"), ("memory.swap.current", "0\n"), ("memory.peak", "2147483648\n")] {
            std::fs::write(dir.join(file), v).unwrap();
        }
        let u = usage(&dir);
        assert_eq!((u.memory, u.swap, u.memory_peak, u.swap_peak), (GIB, 0, 2 * GIB, 0), "a missing file reads 0");
        let g = Guard { unit: "u".into(), memory_high: 11 * GIB, memory_max: 12 * GIB, swap_max: 4 * GIB };
        assert_eq!(u.line(&g), "# game memory: 1.0 GB of 12.0 GB in memory, 0.0 GB of 4.0 GB in swap (peaks 2.0 GB and 0.0 GB)");
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(cgroup_dir("/user.slice/x.scope"), std::path::Path::new("/sys/fs/cgroup/user.slice/x.scope"));
    }

    #[test]
    fn the_game_is_ended_when_it_stalls_on_memory_twice_in_a_row() {
        let info = "MemTotal: 16000000 kB\nMemAvailable: 8000000 kB\nSwapTotal: 16000000 kB\nSwapFree: 12000000 kB\n";
        let calm = parse_strain("some avg10=5.00 avg60=1.00 avg300=0.00 total=1\nfull avg10=2.50 avg60=0 avg300=0 total=1\n", info);
        assert_eq!(calm.stall, 2.5);
        assert_eq!((calm.ram, calm.available), (16000000 * 1024, 8000000 * 1024));
        assert!(calm.too_much().is_none());
        let stuck = parse_strain("some avg10=90.00 avg60=0 avg300=0 total=1\nfull avg10=55.10 avg60=0 avg300=0 total=1\n", info);
        assert!(stuck.too_much().unwrap().contains("55%"));
        let mut w = Watch::default();
        assert!(w.check(&stuck).is_none(), "one reading is let pass");
        assert!(w.check(&calm).is_none());
        assert!(w.check(&stuck).is_none(), "the count starts over");
        assert!(w.check(&stuck).is_some());
    }

    #[test]
    fn the_game_is_ended_before_systemd_oomd_would_end_the_desktop() {
        let at = |available, swap_free| Strain { available, ram: 16 * GIB, swap_free, swap_total: 16 * GIB, ..Strain::default() };
        assert!(at(GIB / 2, GIB).too_much().unwrap().contains("left"));
        // oomd acts at 90% of swap used; the game goes at two thirds.
        assert!(at(GIB, 5 * GIB).too_much().is_some(), "two thirds of swap used, little memory");
        assert!(at(GIB / 2, 8 * GIB).too_much().is_some(), "under a sixteenth of RAM, swap or not");
        assert!(at(GIB + GIB / 8, 8 * GIB).too_much().is_none(), "swap still there");
        assert!(at(2 * GIB, GIB).too_much().is_none(), "memory still there");
        assert!(parse_strain("", "").too_much().is_none(), "nothing read, nothing done");
    }

    #[test]
    fn the_game_is_ended_when_the_whole_computer_stalls() {
        let s = Strain { system_stall: full_avg10("some avg10=60.00 avg60=0 avg300=0 total=1\nfull avg10=24.00 avg60=0 avg300=0 total=1\n"), ..Strain::default() };
        assert_eq!(s.system_stall, 24.0);
        assert!(s.too_much().unwrap().contains("whole computer"));
        assert!(Strain { system_stall: 5.0, ..Strain::default() }.too_much().is_none());
    }

    #[test]
    fn mem_total_is_read_in_kib() {
        let info = "MemFree:  1000 kB\nMemTotal:       16452588 kB\nSwapTotal: 0 kB\n";
        assert_eq!(parse_mem_total(info), Some(16452588 * 1024));
        assert_eq!(parse_mem_total("nothing"), None);
    }

    #[test]
    fn the_command_runs_in_its_own_scope_with_the_ceilings() {
        let g = Guard { unit: "sixlauncher-game-7-0".into(), memory_high: 11 * GIB, memory_max: 12 * GIB, swap_max: 4 * GIB };
        let argv: Vec<OsString> = vec!["/p/proton".into(), "runinprefix".into(), "game.exe".into()];
        let wrapped = g.wrap(&argv);
        let text: Vec<String> = wrapped.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(&text[..3], ["systemd-run", "--user", "--scope"]);
        assert!(text.contains(&"--unit=sixlauncher-game-7-0".to_owned()));
        assert!(text.contains(&format!("--property=MemoryHigh={}", 11 * GIB)));
        assert!(text.contains(&format!("--property=MemoryMax={}", 12 * GIB)));
        assert!(text.contains(&format!("--property=MemorySwapMax={}", 4 * GIB)));
        assert!(!text.iter().any(|a| a == "--collect"), "kept after a failure, to ask why it ended");
        let sep = text.iter().position(|a| a == "--").unwrap();
        assert_eq!(&text[sep + 1..], ["/p/proton", "runinprefix", "game.exe"]);
        assert!(g.describe().contains("12.0 GB") && g.describe().contains("4.0 GB"));
    }
}
