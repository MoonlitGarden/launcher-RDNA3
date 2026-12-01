//! Whether the game's files are on a spinning disk (a hard drive, HDD).
//!
//! A hard drive reads a file's scattered pieces at a few MB/s: the game's folder on a 5,400 RPM
//! 2.5" drive read 256 KB pieces at 10.8 MB/s, 21 ms each (67 ms the slowest), against 87 MB/s
//! read in order (2026-11-30). The title streams its world, sound and cutscenes from 200 GB of
//! packs while it plays, and VIctory reads them with a worker for every processor (24 at once
//! on an i9-12900KS): on an HDD the head jumps between them, each waits behind the others, and
//! objects stood untextured and sound stuttered. So the launcher gives VIctory fewer readers
//! there ([`HDD_DSTORAGE_WORKERS`]) and Verificação says the game is on an HDD.
//!
//! The disk is found from the folder's mount (`/proc/self/mountinfo`) and its block device's
//! `queue/rotational` in sysfs; a partition asks its disk, a device-mapper or RAID volume the
//! disks under it.

use std::fs;
use std::path::{Path, PathBuf};

/// VIctory's DirectStorage workers when the game is on an HDD (`VICTORY_DSTORAGE_WORKERS`):
/// a few reads in flight keep the drive busy without its head jumping between 24 of them.
pub const HDD_DSTORAGE_WORKERS: usize = 4;

/// The disk under `path`: its device name (`sdc`) and whether it spins. `None` when it cannot
/// be told (no such device in sysfs: a network share, tmpfs, Windows).
pub fn rotational(path: &Path) -> Option<(String, bool)> {
    let path = fs::canonicalize(path).ok()?;
    let source = mount_source(&fs::read_to_string("/proc/self/mountinfo").ok()?, &path)?;
    let dev = fs::canonicalize(&source).unwrap_or_else(|_| PathBuf::from(&source));
    let name = dev.file_name()?.to_str()?.to_owned();
    let spins = spins(Path::new("/sys/class/block"), &name)?;
    Some((disk_name(Path::new("/sys/class/block"), &name), spins))
}

/// Whether the game's folder is on a spinning disk (`false` when it cannot be told).
pub fn on_hdd(path: &Path) -> bool {
    rotational(path).is_some_and(|(_, spins)| spins)
}

/// The source device of the mount holding `path` (the longest mount point that is a prefix of
/// it), from `/proc/self/mountinfo`'s text.
pub fn mount_source(mountinfo: &str, path: &Path) -> Option<String> {
    let mut best: Option<(usize, String)> = None;
    for line in mountinfo.lines() {
        let fields: Vec<&str> = line.split(' ').collect();
        let Some(dash) = fields.iter().position(|f| *f == "-") else { continue };
        let (Some(point), Some(source)) = (fields.get(4), fields.get(dash + 2)) else { continue };
        let point = unescape(point);
        if !path.starts_with(&point) {
            continue;
        }
        let depth = Path::new(&point).components().count();
        // Later lines mount over earlier ones at the same point.
        if best.as_ref().is_none_or(|(d, _)| depth >= *d) {
            best = Some((depth, unescape(source)));
        }
    }
    best.map(|(_, s)| s).filter(|s| s.starts_with("/dev/"))
}

/// mountinfo's octal escapes (`\040` for a space).
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            out.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether block device `name` spins, from `sys` (`/sys/class/block`): its own
/// `queue/rotational`, its disk's for a partition, or any of the devices under it
/// (`slaves/`) for a device-mapper or RAID volume.
fn spins(sys: &Path, name: &str) -> Option<bool> {
    let dev = sys.join(name);
    let under: Vec<String> = fs::read_dir(dev.join("slaves"))
        .map(|d| d.filter_map(|e| e.ok()?.file_name().into_string().ok()).collect())
        .unwrap_or_default();
    if !under.is_empty() {
        let found: Vec<bool> = under.iter().filter_map(|u| spins(sys, u)).collect();
        return (!found.is_empty()).then(|| found.contains(&true));
    }
    let own = |d: &Path| fs::read_to_string(d.join("queue/rotational")).ok().map(|v| v.trim() == "1");
    own(&dev).or_else(|| own(&fs::canonicalize(&dev).ok()?.parent()?.to_path_buf()))
}

/// The whole disk's name for a partition (`sdc1` → `sdc`), else `name`.
fn disk_name(sys: &Path, name: &str) -> String {
    let dev = sys.join(name);
    if dev.join("partition").exists() {
        if let Some(parent) = fs::canonicalize(&dev).ok().and_then(|d| d.parent()?.file_name()?.to_str().map(str::to_owned)) {
            return parent;
        }
    }
    name.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOUNTINFO: &str = "\
23 1 0:22 /@ / rw,relatime shared:1 - btrfs /dev/sda2 rw,ssd
40 23 0:35 / /home rw,relatime shared:2 - btrfs /dev/sda2 rw,ssd
71 23 0:40 / /run/media/me/My\\040Disk rw,relatime shared:9 - ext4 /dev/sdc1 rw
72 23 0:41 / /tmp rw shared:10 - tmpfs tmpfs rw";

    #[test]
    fn the_mount_of_a_folder() {
        let at = |p: &str| mount_source(MOUNTINFO, Path::new(p));
        assert_eq!(at("/run/media/me/My Disk/Downloads/GTA6").as_deref(), Some("/dev/sdc1"), "the escaped space");
        assert_eq!(at("/home/me/games").as_deref(), Some("/dev/sda2"));
        assert_eq!(at("/run/media/me/My Diskette").as_deref(), Some("/dev/sda2"), "a prefix of a name is not the mount");
        assert_eq!(at("/tmp/game"), None, "no block device");
    }

    #[cfg(unix)]
    #[test]
    fn a_partition_asks_its_disk_and_a_volume_those_under_it() {
        let h = crate::testutil::TempHome::new();
        let sys = h.path().join("block");
        let devices = h.path().join("devices");
        let disk = |name: &str, rot: &str| {
            fs::create_dir_all(devices.join(name).join("queue")).unwrap();
            fs::write(devices.join(name).join("queue/rotational"), rot).unwrap();
        };
        disk("sdc", "1\n");
        disk("sda", "0\n");
        fs::create_dir_all(devices.join("sdc/sdc1")).unwrap();
        fs::write(devices.join("sdc/sdc1/partition"), "1").unwrap();
        fs::create_dir_all(devices.join("dm-0/slaves")).unwrap();
        fs::create_dir_all(&sys).unwrap();
        for (link, to) in [("sdc", "sdc"), ("sdc1", "sdc/sdc1"), ("sda", "sda"), ("dm-0", "dm-0")] {
            std::os::unix::fs::symlink(devices.join(to), sys.join(link)).unwrap();
        }
        std::os::unix::fs::symlink(sys.join("sdc1"), devices.join("dm-0/slaves/sdc1")).unwrap();
        assert_eq!(spins(&sys, "sdc1"), Some(true));
        assert_eq!(disk_name(&sys, "sdc1"), "sdc");
        assert_eq!(spins(&sys, "sda"), Some(false));
        assert_eq!(spins(&sys, "dm-0"), Some(true), "an encrypted volume on the HDD");
        assert_eq!(spins(&sys, "nvme9n1"), None);
    }
}
