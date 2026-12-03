//! The compatibility layers SixLauncher starts: VIctory (VIctory-NVIDIA's build on NVIDIA cards,
//! VIctory-AMD's on AMD) and XCL (LinuxCL).
//!
//! Each one is a Windows executable built from its repository. This module
//! turns the configuration into the command line and environment each one
//! documents in its README:
//!
//! * VIctory: `victory.exe play <title exe> [--series-s]` (the NVIDIA fork's start; `run <title
//!   exe> --execute [--console series-s] -- <title args>` when there are title args) with `VICTORY_GAME_DIR`, `VICTORY_DATA_DIR`, `VICTORY_CACHE_DIR`.
//! * XCL: `xcl.exe run <game folder> [-- title args]` with `XCL_DATA_ROOT`,
//!   `XCL_DXC_DIR` (DXC's `dxcompiler.dll` + `dxil.dll`) and `XCL_OPUS_DIR`
//!   (`opus.dll`: under Wine there is no Media Foundation Opus decoder).
//!
//! Every path goes through [`paths::to_windows`], because Wine hands arguments
//! and environment variables to the program unchanged.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::config::{BackendKind, Config, Console};
use crate::paths::to_windows;
use crate::{Error, Result};

pub const MACHINE_X86_64: u16 = 0x8664;

/// What to run: the backend's own arguments and environment.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub exe: PathBuf,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

fn require(cfg: &Config) -> Result<(PathBuf, PathBuf)> {
    let exe = cfg.backend_exe().ok_or_else(|| Error::Config("no backend executable (victory.exe or xcl.exe) is set".into()))?;
    let game = cfg.game_dir().ok_or_else(|| Error::Game("no game folder is set".into()))?;
    Ok((exe, game))
}

pub fn victory_plan(cfg: &Config, game_exe: &Path) -> Result<Plan> {
    let (exe, game) = require(cfg)?;
    // `play`: the NVIDIA fork's own start (VIctory-NVIDIA `apps/victory/src/play.rs`), with the
    // settings it plays with, the F1 menu's `victory-settings.txt` applied, DLSS / frame
    // generation and its log; `run` starts the title bare, without any of them. Title arguments
    // (which `play` has no place for) keep `run`, and so does VIctory-AMD's build, which has
    // no `play` (its own start is a PowerShell launcher, and Proton has no PowerShell).
    if cfg.game.args.is_empty() && has_play(&exe) {
        let mut args = vec!["play".into(), to_windows(game_exe)];
        if cfg.backend.console == Console::SeriesS {
            args.push("--series-s".into());
        }
        // The game window's settings as `--set` switches: `play` clears every `VICTORY_...`
        // variable from its environment but a few paths (play.rs KEPT) before it puts its own
        // settings in, so set as variables they never reached the game.
        for (k, v) in victory_window(cfg) {
            args.extend(["--set".into(), format!("{k}={v}")]);
        }
        // VIctory's own FULLSCREEN (aspect-fitted, centred, a black window behind) is off: the
        // window is the launcher's mode, borderless covering the whole monitor.
        args.extend(["--set".into(), "VICTORY_FULLSCREEN=".into()]);
        // The start's notice (frame generation, audio, the first start's restart) to the log the
        // launcher shows, not drawn over the game's first 30 seconds (SixLauncher's fork, panel.rs).
        args.extend(["--set".into(), "VICTORY_NOTICE=log".into()]);
        // The F1 menu's settings are the launcher's (Configurações > Gráficos): F1 does nothing in
        // the game, and the performance explainer does not open by itself on a new build's first
        // start (it covered the picture for a minute, "YOUR GPU IS FULLY BUSY").
        args.extend(["--set".into(), "VICTORY_MENU_F1=0".into(), "--set".into(), "VICTORY_ADVISOR_FIRST=0".into()]);
        // The shaders are the launcher's to prepare (Preparar shaders, `victory preload`, with its
        // bar): `play`'s own preload on a new build's first start is skipped (a warm-up of 0
        // seconds is no restart either, play.rs).
        args.extend(["--set".into(), "VICTORY_WARMUP_RESTART=0".into()]);
        // Textures no shader read lately leave the card under pressure, for those waiting: on an
        // 8 GB card 1,502 to 5,887 textures waited for room with every texture still named by a
        // slot (slot eviction let none go) and objects were drawn without them (2026-11-30).
        // VIctory turned it off for foliage that flickered; untextured objects are worse.
        if !cfg.env.contains_key("VICTORY_SAMPLED_EVICT") {
            args.extend(["--set".into(), "VICTORY_SAMPLED_EVICT=1".into()]);
        }
        // A PC of 16 GB or less: fewer shaders made at once (8 workers otherwise). The driver
        // compiles in the game's process, up to a gigabyte each; 7 at once on 16 GB filled the
        // memory, compiles failed (0x8007000E) and the memory guard ended the game (2026-11-30).
        if low_ram() && !cfg.env.contains_key("VICTORY_PIPELINE_WORKERS") {
            args.extend(["--set".into(), format!("VICTORY_PIPELINE_WORKERS={VICTORY_LOW_RAM_WORKERS}")]);
        }
        // The first start's preload, the same: it warmed pipelines in 16 processes of up to a
        // gigabyte each on 16 GB (2026-11-30).
        // With swap on a disk, title memory goes back to RAM (VIctory's default on 16 GB keeps
        // up to 4 GB of it in the card's memory to spare RAM): 2 GB of an 8 GB card held those
        // copies, and 5,887 textures waited for room, objects drawn without them (2026-11-30).
        if low_ram() && crate::memguard::disk_swap_for_run() > 0 && !cfg.env.contains_key("VICTORY_WINDOWS_BAR_MB") {
            args.extend(["--set".into(), format!("VICTORY_WINDOWS_BAR_MB={VICTORY_SWAP_WINDOWS_BAR_MB}")]);
        }
        if low_ram() && !cfg.env.contains_key("VICTORY_PRELOAD_JOBS") {
            args.extend(["--set".into(), format!("VICTORY_PRELOAD_JOBS={VICTORY_LOW_RAM_PRELOAD_JOBS}")]);
        }
        // The game's files on a hard drive: fewer readers (one for each processor otherwise, 24
        // on an i9-12900KS), so the drive's head does not jump between them (crate::disk).
        if let Some(n) = hdd_dstorage_workers(cfg, &game) {
            args.extend(["--set".into(), format!("VICTORY_DSTORAGE_WORKERS={n}")]);
        }
        // The player's own VICTORY_ variables (Opções avançadas, `[env]`): `play` clears those it
        // does not keep, so they go as switches too (`VICTORY_WINDOWS_BAR_MB` there never reached
        // the game, and the launcher's own value was left out for it).
        for (k, v) in cfg.env.iter().filter(|(k, _)| k.starts_with("VICTORY_")) {
            args.extend(["--set".into(), format!("{k}={v}")]);
        }
        let env = BTreeMap::from([
            ("VICTORY_GAME_DIR".into(), to_windows(&game)),
            ("VICTORY_DATA_DIR".into(), to_windows(&cfg.data_dir())),
            ("VICTORY_CACHE_DIR".into(), to_windows(&cfg.cache_dir())),
        ]);
        return Ok(Plan { exe, args, env });
    }
    let mut args = vec!["run".into(), to_windows(game_exe), "--execute".into(), "--unimplemented".into()];
    args.push(cfg.backend.unimplemented.arg().into());
    if cfg.backend.console != Console::SeriesX {
        args.extend(["--console".into(), cfg.backend.console.arg().into()]);
    }
    if !cfg.game.args.is_empty() {
        args.push("--".into());
        args.extend(cfg.game.args.iter().cloned());
    }
    let mut env = BTreeMap::from([
        ("VICTORY_GAME_DIR".into(), to_windows(&game)),
        ("VICTORY_DATA_DIR".into(), to_windows(&cfg.data_dir())),
        ("VICTORY_CACHE_DIR".into(), to_windows(&cfg.cache_dir())),
    ]);
    // `run` keeps its environment: the same switches `play` gets as `--set` (VIctory-AMD's build).
    env.extend(victory_window(cfg));
    env.extend([
        ("VICTORY_FULLSCREEN".to_owned(), String::new()),
        ("VICTORY_NOTICE".to_owned(), "log".to_owned()),
        ("VICTORY_MENU_F1".to_owned(), "0".to_owned()),
        ("VICTORY_ADVISOR_FIRST".to_owned(), "0".to_owned()),
    ]);
    if !cfg.env.contains_key("VICTORY_SAMPLED_EVICT") {
        env.insert("VICTORY_SAMPLED_EVICT".into(), "1".into());
    }
    if low_ram() && !cfg.env.contains_key("VICTORY_PIPELINE_WORKERS") {
        env.insert("VICTORY_PIPELINE_WORKERS".into(), VICTORY_LOW_RAM_WORKERS.to_string());
    }
    if let Some(n) = hdd_dstorage_workers(cfg, &game) {
        env.insert("VICTORY_DSTORAGE_WORKERS".into(), n.to_string());
    }
    Ok(Plan { exe, args, env })
}

/// VIctory's DirectStorage workers for a game on a hard drive, unless the player set them.
fn hdd_dstorage_workers(cfg: &Config, game: &Path) -> Option<usize> {
    (!cfg.env.contains_key("VICTORY_DSTORAGE_WORKERS") && crate::disk::on_hdd(game)).then_some(crate::disk::HDD_DSTORAGE_WORKERS)
}

/// A PC of 16 GB of RAM or less.
fn low_ram() -> bool {
    crate::memguard::ram_for_run().is_some_and(|r| r <= 33 * crate::memguard::GIB / 2)
}

/// `victory.exe preload <game folder>` with a run's environment (the same cache and data
/// folders), [`crate::prep::jobs`] processes at a time on a small PC: the launcher's Preparar
/// shaders.
pub fn victory_prepare_plan(cfg: &Config) -> Result<Plan> {
    let (exe, game) = require(cfg)?;
    let args = vec!["preload".into(), to_windows(&game)];
    let mut env = BTreeMap::from([
        ("VICTORY_GAME_DIR".into(), to_windows(&game)),
        ("VICTORY_DATA_DIR".into(), to_windows(&cfg.data_dir())),
        ("VICTORY_CACHE_DIR".into(), to_windows(&cfg.cache_dir())),
    ]);
    if let Some(n) = crate::prep::jobs().filter(|_| !cfg.env.contains_key("VICTORY_PRELOAD_JOBS")) {
        env.insert("VICTORY_PRELOAD_JOBS".into(), n.to_string());
    }
    if low_ram() && !cfg.env.contains_key("VICTORY_PIPELINE_WORKERS") {
        env.insert("VICTORY_PIPELINE_WORKERS".into(), VICTORY_LOW_RAM_WORKERS.to_string());
    }
    Ok(Plan { exe, args, env })
}

/// Whether the VIctory build at `exe` has SixLauncher's `play`: VIctory-NVIDIA's does,
/// VIctory-AMD's does not (said by the builder's entry it was installed from: its `card` or
/// its repository).
pub fn has_play(exe: &Path) -> bool {
    let Some(source) = exe.parent().and_then(crate::update::installed_source) else { return true };
    let amd_card = source.card.as_deref() == Some("amd");
    let amd_repo = source.repo.as_deref().is_some_and(|r| r.to_ascii_lowercase().ends_with("/victory-amd"));
    !(amd_card || amd_repo)
}

/// Shader workers for VIctory-NVIDIA on a PC of 16 GB or less.
pub const VICTORY_LOW_RAM_WORKERS: usize = 3;
/// Title memory VIctory keeps in the card's memory on a PC of 16 GB or less with swap on a disk,
/// in MB (`VICTORY_WINDOWS_BAR_MB`; 4096 by default there): the rest is the textures'.
pub const VICTORY_SWAP_WINDOWS_BAR_MB: u64 = 1024;
/// Preload processes (and translation threads) for VIctory-NVIDIA on a PC of 16 GB or less.
pub const VICTORY_LOW_RAM_PRELOAD_JOBS: usize = 4;

/// The game window's settings (`[window]`) as VIctory's switches: `VICTORY_WINDOW_MODE`
/// (maximized, or borderless over the monitor), `VICTORY_WINDOW_MAX` and
/// `VICTORY_WINDOW_TOPMOST` (SixLauncher's forks, `lifecycle.rs`).
pub fn victory_window(cfg: &Config) -> Vec<(String, String)> {
    use crate::config::WindowMode;
    let s = &cfg.window;
    let mut env = Vec::new();
    match s.mode {
        WindowMode::Windowed => {}
        WindowMode::Maximized => env.push(("VICTORY_WINDOW_MODE".into(), "maximized".into())),
        WindowMode::Borderless => env.push(("VICTORY_WINDOW_MODE".into(), "borderless".into())),
    }
    if let Some((w, h)) = crate::config::window_size(&s.max) {
        env.push(("VICTORY_WINDOW_MAX".into(), format!("{w}x{h}")));
    }
    if s.always_on_top {
        env.push(("VICTORY_WINDOW_TOPMOST".into(), "1".into()));
    }
    env
}

pub fn xcl_plan(cfg: &Config, game_exe: &Path) -> Result<Plan> {
    let (exe, game) = require(cfg)?;
    // XCL takes the folder and finds the executable through MicrosoftGame.config
    // itself; an explicitly chosen executable is passed as a file instead.
    let explicit = cfg.game.exe.as_deref().is_some_and(|e| !e.is_empty());
    let target = if explicit { game_exe.to_path_buf() } else { game };
    let mut args = vec!["run".into(), to_windows(&target)];
    if !cfg.game.args.is_empty() {
        args.push("--".into());
        args.extend(cfg.game.args.iter().cloned());
    }
    let mut env = BTreeMap::from([("XCL_DATA_ROOT".into(), to_windows(&cfg.data_dir()))]);
    if let Some(d) = cfg.dxc_dir() {
        env.insert("XCL_DXC_DIR".into(), to_windows(&d));
    }
    if let Some(d) = cfg.opus_dir() {
        env.insert("XCL_OPUS_DIR".into(), to_windows(&d));
    }
    Ok(Plan { exe, args, env })
}

pub fn custom_plan(cfg: &Config) -> Result<Plan> {
    let exe = cfg.custom_script().ok_or_else(|| {
        Error::Config("no custom launch script is set".into())
    })?;

    Ok(Plan {
        exe,
        args: cfg.custom.args.clone(),
        env: cfg.env.clone(),
    })
}

pub fn plan(cfg: &Config, game_exe: &Path) -> Result<Plan> {
    match cfg.backend.kind {
        BackendKind::Victory => victory_plan(cfg, game_exe),
        BackendKind::Xcl => xcl_plan(cfg, game_exe),
        BackendKind::Custom => custom_plan(cfg),
    }
}

/// The PE machine field of `exe` (0x8664 for x86-64), or None if it is not a PE file.
pub fn pe_machine(exe: &Path) -> Option<u16> {
    let mut head = vec![0u8; 0x1000];
    let n = fs::File::open(exe).ok()?.read(&mut head).ok()?;
    let head = &head[..n];
    if head.len() < 0x40 || &head[..2] != b"MZ" {
        return None;
    }
    let off = u32::from_le_bytes(head[0x3C..0x40].try_into().ok()?) as usize;
    if off + 6 > head.len() || &head[off..off + 4] != b"PE\0\0" {
        return None;
    }
    Some(u16::from_le_bytes([head[off + 4], head[off + 5]]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths;

    #[test]
    fn victory_amd_has_no_play() {
        let t = tempfile::tempdir().unwrap();
        let exe = t.path().join("victory.exe");
        assert!(has_play(&exe), "no source: the NVIDIA fork's start");
        let source = |repo: &str, card: Option<&str>| {
            let card = card.map_or(String::new(), |c| format!(r#","card":"{c}""#));
            std::fs::write(
                t.path().join("SIXLAUNCHER_SOURCE.json"),
                format!(r#"{{"file":"f","sha256":"s","size":1,"commit":"c","repo":"{repo}"{card}}}"#),
            )
            .unwrap();
        };
        source("SixLauncher/VIctory-NVIDIA", Some("nvidia"));
        assert!(has_play(&exe));
        source("SixLauncher/VIctory-AMD", Some("amd"));
        assert!(!has_play(&exe));
        source("SixLauncher/VIctory-AMD", None);
        assert!(!has_play(&exe), "an entry from before `card`");
    }
    use crate::testutil::{self, TempHome};

    fn cfg(h: &TempHome) -> (Config, PathBuf) {
        let game = testutil::fake_game(h.path());
        let mut cfg = Config::default();
        cfg.game.dir = Some(game.clone());
        cfg.backend.kind = BackendKind::Victory;
        cfg.backend.exe = Some(h.path().join("b/victory.exe"));
        (cfg, game)
    }

    #[test]
    fn victory_command_line() {
        let h = TempHome::new();
        let (mut cfg, game) = cfg(&h);
        cfg.backend.console = Console::SeriesS;
        let played = plan(&cfg, &game.join("bin/title.exe")).unwrap();
        assert_eq!(
            played.args,
            ["play", &paths::to_windows(&game.join("bin/title.exe")), "--series-s", "--set", "VICTORY_FULLSCREEN=", "--set", "VICTORY_NOTICE=log", "--set", "VICTORY_MENU_F1=0", "--set", "VICTORY_ADVISOR_FIRST=0", "--set", "VICTORY_WARMUP_RESTART=0", "--set", "VICTORY_SAMPLED_EVICT=1"],
            "the fork's own start, its start notice to the log"
        );
        assert!(!played.args.iter().any(|a| a.starts_with("VICTORY_WINDOW_")), "windowed: nothing set");
        cfg.window.mode = crate::config::WindowMode::Borderless;
        cfg.window.max = "1600x900".into();
        cfg.window.always_on_top = true;
        let windowed = plan(&cfg, &game.join("bin/title.exe")).unwrap();
        // As `--set` switches: `play` clears VICTORY_ variables it does not keep.
        let sets: Vec<&str> = windowed.args.windows(2).filter(|w| w[0] == "--set").map(|w| w[1].as_str()).collect();
        assert_eq!(sets, ["VICTORY_WINDOW_MODE=borderless", "VICTORY_WINDOW_MAX=1600x900", "VICTORY_WINDOW_TOPMOST=1", "VICTORY_FULLSCREEN=", "VICTORY_NOTICE=log", "VICTORY_MENU_F1=0", "VICTORY_ADVISOR_FIRST=0", "VICTORY_WARMUP_RESTART=0", "VICTORY_SAMPLED_EVICT=1"]);
        let mut mine = cfg.clone();
        mine.game.args.clear();
        mine.env.insert("VICTORY_SAMPLED_EVICT".into(), "0".into());
        mine.env.insert("VICTORY_WINDOWS_BAR_MB".into(), "1024".into());
        let sets: Vec<String> = plan(&mine, &game.join("bin/title.exe")).unwrap().args.windows(2).filter(|w| w[0] == "--set").map(|w| w[1].clone()).collect();
        assert!(sets.contains(&"VICTORY_SAMPLED_EVICT=0".to_owned()) && !sets.contains(&"VICTORY_SAMPLED_EVICT=1".to_owned()), "the player's value wins: {sets:?}");
        assert!(sets.contains(&"VICTORY_WINDOWS_BAR_MB=1024".to_owned()), "a VICTORY_ variable of the player's reaches `play`: {sets:?}");
        assert!(!windowed.env.contains_key("VICTORY_WINDOW_MODE"));
        cfg.game.args = vec!["-x".into()];
        let plan = plan(&cfg, &game.join("bin/title.exe")).unwrap();
        assert_eq!(
            plan.args,
            ["run", &paths::to_windows(&game.join("bin/title.exe")), "--execute", "--unimplemented", "trap", "--console", "series-s", "--", "-x"]
        );
        assert_eq!(plan.env["VICTORY_GAME_DIR"], paths::to_windows(&game));
        assert!(plan.env["VICTORY_DATA_DIR"].starts_with("Z:\\"));
        assert!(plan.env["VICTORY_CACHE_DIR"].ends_with("\\sixlauncher\\victory"));
        assert_eq!(plan.env["VICTORY_WINDOW_MODE"], "borderless", "`run` keeps its environment: the switches go there");
        assert_eq!(plan.env["VICTORY_NOTICE"], "log");
    }

    #[test]
    fn xcl_command_line() {
        let h = TempHome::new();
        let (mut cfg, game) = cfg(&h);
        cfg.backend.kind = BackendKind::Xcl;
        cfg.backend.dxc_dir = Some("/opt/dxc/bin/x64".into());
        let plan = plan(&cfg, &game.join("bin/title.exe")).unwrap();
        assert_eq!(plan.args, ["run".to_string(), paths::to_windows(&game)]);
        assert_eq!(plan.env["XCL_DXC_DIR"], r"Z:\opt\dxc\bin\x64");
        assert!(!plan.env.contains_key("XCL_OPUS_DIR"));
        assert!(plan.env["XCL_DATA_ROOT"].ends_with("\\sixlauncher\\xcl\\data"));
    }

    #[test]
    fn victory_prepare_command_line() {
        let h = TempHome::new();
        let (cfg, game) = cfg(&h);
        let plan = victory_prepare_plan(&cfg).unwrap();
        assert_eq!(plan.args, ["preload".to_string(), paths::to_windows(&game)]);
        assert_eq!(plan.env["VICTORY_GAME_DIR"], paths::to_windows(&game));
        assert_eq!(plan.env["VICTORY_CACHE_DIR"], victory_plan(&cfg, &game.join("bin/title.exe")).unwrap().env["VICTORY_CACHE_DIR"], "the cache a run reads");
    }

    #[test]
    fn pe_machine_reads_the_header() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(pe_machine(&testutil::fake_pe(&t.path().join("a.exe"), 0x8664)), Some(0x8664));
        fs::write(t.path().join("b.exe"), "#!/bin/sh\n").unwrap();
        assert_eq!(pe_machine(&t.path().join("b.exe")), None);
        assert_eq!(pe_machine(&t.path().join("missing.exe")), None);
    }
}
