//! NVIDIA's DLSS and frame generation files (Streamline) for VIctory-NVIDIA, fetched by the
//! launcher.
//!
//! `victory play` fetches them itself with a PowerShell script (`get-nvidia-sdks.ps1`), and
//! Proton has no PowerShell: under it the files never arrived, and every start said "NVIDIA's
//! files did not arrive; the title runs without DLSS and frame generation" (2026-11-30). The
//! launcher gets the same release on Linux, checks it against the SHA-256 written here, and
//! puts the same files where `play` looks for them first: `nvidia-sdk\Streamline\bin\x64`
//! beside `victory-settings.txt` in the prefix (play.rs `streamline_dir`).

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::{net, Error, Result};

/// The Streamline release `get-nvidia-sdks.ps1` fetches.
pub const TAG: &str = "v2.14.16";
const URL: &str = "https://github.com/NVIDIA-RTX/Streamline/releases/download/v2.14.16/streamline-sdk-v2.14.16.zip";
/// The SHA-256 of that archive as NVIDIA's GitHub served it on 2026-11-30.
const SHA256: &str = "32041e51db0cab709a271b72a352281b690c2abbd669a827809401a5dd23956b";
/// Larger than this is not the archive (it is 276 MB).
const MAX_BYTES: u64 = 400 << 20;
/// The files `play` needs (its `$dlls`).
pub const DLLS: [&str; 8] = [
    "sl.interposer.dll",
    "sl.common.dll",
    "sl.dlss.dll",
    "sl.dlss_g.dll",
    "sl.reflex.dll",
    "sl.pcl.dll",
    "nvngx_dlss.dll",
    "nvngx_dlssg.dll",
];

/// `nvidia-sdk` beside VIctory's settings in this configuration's prefix.
pub fn home(cfg: &Config) -> PathBuf {
    let settings = crate::victory_menu::settings_file(cfg);
    settings.parent().unwrap_or(Path::new(".")).join("nvidia-sdk")
}

/// Where the DLLs go: `nvidia-sdk/Streamline/bin/x64`.
pub fn bin(home: &Path) -> PathBuf {
    home.join("Streamline").join("bin").join("x64")
}

/// All of [`DLLS`] are in `bin`.
pub fn installed(bin: &Path) -> bool {
    DLLS.iter().all(|d| bin.join(d).is_file())
}

/// Whether the F1 menu's settings ask for DLSS or frame generation (the menu's defaults do).
pub fn wanted(cfg: &Config) -> bool {
    let settings = crate::victory_menu::read(&crate::victory_menu::settings_file(cfg));
    // The value a start takes: the file's, else the menu's first.
    let get = |k: &str| {
        settings.iter().find(|s| s.item.var == k).and_then(|s| {
            s.current.clone().or_else(|| s.item.values.first().map(|(v, _)| v.clone())).map(|v| v.trim().to_ascii_lowercase())
        })
    };
    let dlss = get("VICTORY_MENU_DLSS").is_some_and(|v| !v.is_empty() && v != "off");
    let framegen = get("VICTORY_MENU_FRAMEGEN").is_some_and(|v| !v.is_empty() && v != "0" && v != "1" && v != "off");
    dlss || framegen
}

/// Puts the files in place when they are missing; the lines say what was done (nothing when
/// they were there).
pub fn ensure(home: &Path, cache: &Path) -> Result<Vec<String>> {
    let bin = bin(home);
    if installed(&bin) {
        return Ok(Vec::new());
    }
    let mut said = vec![format!(
        "VIctory-NVIDIA: fetching NVIDIA's DLSS and frame generation files (Streamline {TAG}, about 276 MB, once) from github.com/NVIDIA-RTX/Streamline, under NVIDIA's licences"
    )];
    fs::create_dir_all(cache)?;
    let zip = cache.join(format!("streamline-sdk-{TAG}.zip"));
    if !file_sha256(&zip).is_ok_and(|h| h == SHA256) {
        download(&zip)?;
    }
    let got = file_sha256(&zip)?;
    if got != SHA256 {
        let _ = fs::remove_file(&zip);
        return Err(Error::Config(format!("{URL}: SHA-256 {got}, not NVIDIA's release ({SHA256}); refused")));
    }
    let n = extract(&zip, home)?;
    let _ = fs::remove_file(&zip);
    if !installed(&bin) {
        return Err(Error::Config(format!("the Streamline archive lacked some of {DLLS:?}")));
    }
    said.push(format!("VIctory-NVIDIA: {n} files of NVIDIA's put in {}", bin.display()));
    Ok(said)
}

fn download(dest: &Path) -> Result<()> {
    let resp = net::agent(Duration::from_secs(1800)).get(URL).call().map_err(|e| net::error(URL, e))?;
    let part = dest.with_extension("zip.part");
    let mut out = fs::File::create(&part)?;
    let mut reader = resp.into_reader().take(MAX_BYTES + 1);
    let mut buf = vec![0u8; 1 << 16];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        out.write_all(&buf[..n])?;
    }
    drop(out);
    if total > MAX_BYTES {
        let _ = fs::remove_file(&part);
        return Err(Error::Config(format!("{URL}: larger than the Streamline release; refused")));
    }
    fs::rename(&part, dest)?;
    Ok(())
}

fn file_sha256(path: &Path) -> Result<String> {
    let mut f = fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Where an archive entry goes under `home`, as `get-nvidia-sdks.ps1` puts it: the DLLs and the
/// licence texts of `bin/x64` (not `development`) into `Streamline/bin/x64`, the top
/// `license.txt` into `Streamline`. None: not wanted.
fn place(name: &str) -> Option<PathBuf> {
    if name == "license.txt" {
        return Some(PathBuf::from("Streamline/license.txt"));
    }
    let file = name.strip_prefix("bin/x64/")?;
    if file.contains('/') {
        return None;
    }
    let wanted = DLLS.contains(&file) || (file.ends_with(".txt") && file.contains("license"));
    wanted.then(|| PathBuf::from("Streamline/bin/x64").join(file))
}

fn extract(zip: &Path, home: &Path) -> Result<usize> {
    let mut archive = zip::ZipArchive::new(fs::File::open(zip)?).map_err(|e| Error::Config(format!("{}: {e}", zip.display())))?;
    let mut n = 0;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| Error::Config(format!("{}: {e}", zip.display())))?;
        let Some(rel) = place(entry.name()) else { continue };
        let to = home.join(rel);
        if let Some(dir) = to.parent() {
            fs::create_dir_all(dir)?;
        }
        let part = to.with_extension("part");
        std::io::copy(&mut entry, &mut fs::File::create(&part)?)?;
        fs::rename(&part, &to)?;
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_release_files_go_where_play_looks() {
        assert_eq!(place("bin/x64/sl.interposer.dll"), Some(PathBuf::from("Streamline/bin/x64/sl.interposer.dll")));
        assert_eq!(place("bin/x64/nvngx_dlssg.dll"), Some(PathBuf::from("Streamline/bin/x64/nvngx_dlssg.dll")));
        assert_eq!(place("bin/x64/nvngx_dlss.license.txt"), Some(PathBuf::from("Streamline/bin/x64/nvngx_dlss.license.txt")));
        assert_eq!(place("license.txt"), Some(PathBuf::from("Streamline/license.txt")));
        assert_eq!(place("bin/x64/development/sl.interposer.dll"), None, "the development build");
        assert_eq!(place("bin/x64/sl.imgui.dll"), None, "not one play uses");
        assert_eq!(place("external/ngx-sdk/license.txt"), None);
    }

    #[test]
    fn installed_needs_every_file() {
        let t = tempfile::tempdir().unwrap();
        let b = bin(t.path());
        fs::create_dir_all(&b).unwrap();
        for d in &DLLS[..7] {
            fs::write(b.join(d), "x").unwrap();
        }
        assert!(!installed(&b));
        fs::write(b.join(DLLS[7]), "x").unwrap();
        assert!(installed(&b));
    }

    #[test]
    fn file_sha256_is_the_files_hash() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("a");
        fs::write(&f, "abc").unwrap();
        assert_eq!(file_sha256(&f).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
