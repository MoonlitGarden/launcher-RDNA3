//! VIctory's shader preparation (`victory preload`): every shader of the title translated, then
//! the pipelines earlier runs used made and put in the pipeline library, before the game runs,
//! so it does not stop to make them while it is played. Its progress lines become the launcher's
//! bar ([`parse`]); a finished preparation is stamped with the build it was made for
//! ([`prepared`]), so Jogar prepares first only when the installed build changed.

use std::fs;
use std::path::PathBuf;

use serde::Serialize;

use crate::config::Config;

/// What a line of the preparation says, for the bar.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum PrepLine {
    /// Step `n` of `steps` (`shaders`, `pipelines`, `library`) began.
    Step { n: u32, steps: u32, name: String },
    /// `done` of `total` of the current step.
    Progress { name: String, done: u64, total: u64 },
    /// The preparation finished.
    Done { seconds: f64 },
}

/// The shader programs the title has (25,789 translated and 196 that do not, 2026-11-30): the
/// translation's total when the build says only its count (VIctory-AMD).
pub const SHADERS_TOTAL: u64 = 26_000;

/// The steps of `victory preload`, in order.
pub const STEPS: [&str; 3] = ["shaders", "pipelines", "library"];

/// The preparation's progress in a line of `victory preload`'s output, if it says any:
///
/// * `25000 shaders in the cache, file 27 of 34 (79 %, 84 % of bytes), 134 s`: translation, the
///   share of bytes (the closest to the time left);
/// * `25789 shaders in the cache, 196 do not translate, 138 s`: translation done;
/// * `88562 pipelines known, 0 made before (...); 1514 to make, 16 processes`: making begins;
/// * `800 of 1514, 61 s`: pipelines made;
/// * `host pipeline library: making 1514 pipelines ...` / `into the pipeline library: ...`;
/// * `1200 of 1514 in the library, 30 s`: into the library;
/// * `Preload done in 4.2 minutes` and the like: the end.
pub fn parse(line: &str) -> Option<PrepLine> {
    let l = line.trim();
    let step = |n: u32| PrepLine::Step { n, steps: STEPS.len() as u32, name: STEPS[n as usize - 1].into() };
    if let Some((count, rest)) = l.split_once(" shaders in the cache") {
        if rest.contains("do not translate") {
            return Some(PrepLine::Progress { name: "shaders".into(), done: 100, total: 100 });
        }
        if !rest.contains(" of ") {
            // VIctory-AMD's count alone (`25000 shaders in the cache, 134 s`): out of the title's.
            let done: u64 = count.trim().parse().ok()?;
            return Some(PrepLine::Progress { name: "shaders".into(), done, total: SHADERS_TOTAL.max(done) });
        }
        // `, file 27 of 34 (79 %, 84 % of bytes)`: the bytes' share.
        let pct = rest.split_once('(')?.1.split(',').nth(1)?.trim().split_once('%')?.0.trim().parse::<f64>().ok()?;
        return Some(PrepLine::Progress { name: "shaders".into(), done: pct.round() as u64, total: 100 });
    }
    if l.contains(" pipelines known") && l.contains(" to make") {
        return Some(step(2));
    }
    if l.starts_with("host pipeline library:") || l.starts_with("into the pipeline library:") {
        return Some(step(3));
    }
    if l.starts_with("Preloading shaders:") {
        return Some(step(1));
    }
    let lower = l.to_ascii_lowercase();
    if lower.starts_with("preload") && (lower.contains(" done") || lower.contains("finished")) {
        let seconds = l.split_whitespace().find_map(|w| w.parse::<f64>().ok()).unwrap_or(0.0);
        return Some(PrepLine::Done { seconds });
    }
    // `800 of 1514, 61 s` / `1200 of 1514 in the library, 30 s`
    let (done, rest) = l.split_once(" of ")?;
    let done: u64 = done.trim().parse().ok()?;
    let total: u64 = rest.split([',', ' ']).next()?.parse().ok()?;
    if !rest.trim_end().ends_with(" s") {
        return None;
    }
    let name = if rest.contains(" library") { "library" } else { "pipelines" };
    Some(PrepLine::Progress { name: name.into(), done, total })
}

/// Processes and threads for the preparation: 4 on a PC of 16 GB or less (it made pipelines in 16
/// processes of up to a gigabyte each there, 2026-11-30), else VIctory's own choice (None).
pub fn jobs() -> Option<usize> {
    crate::memguard::ram_for_run()
        .is_some_and(|r| r <= 33 * crate::memguard::GIB / 2)
        .then_some(crate::backends::VICTORY_LOW_RAM_PRELOAD_JOBS)
}

/// The stamp of a finished preparation, in the cache folder.
fn stamp_file(cfg: &Config) -> PathBuf {
    cfg.cache_dir().join("prepared.txt")
}

/// What a preparation's library is made under, besides the build: `vkd3d-cache-off` since the
/// pipeline library holds the pipelines themselves (`launch::VICTORY_VKD3D_CACHE`); one made
/// before holds references only, and is made again.
const MADE_UNDER: &str = "vkd3d-cache-off";

/// The installed build's commit (or its executable's size and time when it has none), and
/// [`MADE_UNDER`]: what a preparation is good for.
fn build_id(cfg: &Config) -> Option<String> {
    // The player's own VICTORY_ switches too: the translator's are part of its cache's key
    // (VICTORY_WAVE_FOLDED_SKIP and the like), so a change of them is a preparation to make again.
    let switches: Vec<String> = cfg.env.iter().filter(|(k, _)| k.starts_with("VICTORY_")).map(|(k, v)| format!("{k}={v}")).collect();
    build_of(cfg).map(|b| if switches.is_empty() { format!("{b} {MADE_UNDER}") } else { format!("{b} {MADE_UNDER} {}", switches.join(" ")) })
}

fn build_of(cfg: &Config) -> Option<String> {
    let exe = cfg.backend_exe()?;
    let dir = exe.parent()?;
    if let Some(source) = crate::update::installed_source(dir) {
        return Some(source.commit);
    }
    let meta = fs::metadata(&exe).ok()?;
    let at = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some(format!("{} bytes, {at}", meta.len()))
}

/// Whether the shaders were prepared for the installed build.
pub fn prepared(cfg: &Config) -> bool {
    let Some(id) = build_id(cfg) else { return false };
    fs::read_to_string(stamp_file(cfg)).is_ok_and(|s| s.lines().next() == Some(id.as_str()))
}

/// Notes a finished preparation for the installed build.
pub fn mark_prepared(cfg: &Config) -> crate::Result<()> {
    let id = build_id(cfg).ok_or_else(|| crate::Error::Config("no VIctory build installed".into()))?;
    fs::create_dir_all(cfg.cache_dir())?;
    fs::write(stamp_file(cfg), format!("{id}\nshaders prepared by `victory preload`\n"))?;
    Ok(())
}

/// Where the stamp is (for messages).
pub fn stamp_path(cfg: &Config) -> PathBuf {
    stamp_file(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_of_the_players_victory_switches_is_prepared_again() {
        let h = crate::testutil::TempHome::new();
        let mut cfg = Config::default();
        cfg.backend.exe = Some(crate::testutil::fake_pe(&h.path().join("rt/victory.exe"), 0x8664));
        mark_prepared(&cfg).unwrap();
        assert!(prepared(&cfg));
        cfg.env.insert("VICTORY_WAVE_FOLDED_SKIP".into(), "ptfx_CS_lightAtlas".into());
        assert!(!prepared(&cfg), "the translator's switch changed");
        mark_prepared(&cfg).unwrap();
        assert!(prepared(&cfg));
        cfg.env.insert("DXVK_HUD".into(), "1".into());
        assert!(prepared(&cfg), "other variables do not count");
    }

    #[test]
    fn victory_preload_lines() {
        let p = |name: &str, done, total| Some(PrepLine::Progress { name: name.into(), done, total });
        assert_eq!(parse("Preloading shaders: every shader of the title is translated, then"), Some(PrepLine::Step { n: 1, steps: 3, name: "shaders".into() }));
        assert_eq!(parse("25000 shaders in the cache, file 27 of 34 (79 %, 84 % of bytes), 134 s"), p("shaders", 84, 100));
        assert_eq!(parse("25789 shaders in the cache, 196 do not translate, 138 s"), p("shaders", 100, 100));
        assert_eq!(parse("13000 shaders in the cache, 61 s"), p("shaders", 13_000, SHADERS_TOTAL), "VIctory-AMD's count");
        assert_eq!(
            parse("88562 pipelines known, 0 made before (0080a14867e1ab19, on NVIDIA GeForce RTX 3050), 0 bad; 1514 to make, 16 processes"),
            Some(PrepLine::Step { n: 2, steps: 3, name: "pipelines".into() })
        );
        assert_eq!(parse("800 of 1514, 61 s"), p("pipelines", 800, 1514));
        assert_eq!(parse("host pipeline library: making 1514 pipelines on 4 threads"), Some(PrepLine::Step { n: 3, steps: 3, name: "library".into() }));
        assert_eq!(parse("1200 of 1514 in the library, 30 s"), p("library", 1200, 1514));
        assert_eq!(parse("1588 of 1588 in the pipeline library in 150 s"), p("library", 1588, 1588));
        assert_eq!(parse("    195  converter shader.dxil v1: GFX10 code at 0x0: a container"), None);
        assert_eq!(parse("file 27 of 34"), None, "not a count of the steps");
    }
}
