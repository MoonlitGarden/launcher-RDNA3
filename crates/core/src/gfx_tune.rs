//! Graphics settings tuned to the card that runs the game: the F1 menu's settings
//! (`victory_menu`) and the console it runs as, picked from the card's family, its memory and
//! the PC's RAM.
//!
//! A card is placed in a [`Tier`] by its model ([`speed`], about an RTX 3050's speed as 5), then
//! held back by what it has room for: on an 8 GB card the Series S world at 540 lines filled the
//! card's memory and objects were drawn without textures (2026-11-30), so 8 GB is at most
//! [`Tier::Low`]; on 16 GB of RAM VIctory asks for 32 GB and the game swapped, so 16 GB of RAM is
//! at most [`Tier::Medium`].
//!
//! Each tier's settings follow how `victory play` reads the menu (VIctory-NVIDIA
//! `apps/victory/src/play.rs`): as a Series S with DLSS on, the picture's size picks the DLSS
//! mode (720: quality, 626: balanced, 540: performance, 360: ultra performance); without DLSS
//! (a card that is not an RTX) it stays at 720. Frame generation needs DLSS's upscaling: DLSS
//! frame generation on an RTX 40 or 50, FSR 3 on the RTX 20 and 30.

use serde::Serialize;

use crate::config::{Config, Console};
use crate::gpu::{self, Gpu, Vendor};

/// How much the game asks of a card, from least to most.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Minimum,
    Low,
    Medium,
    High,
    Ultra,
}

/// What held a card below the tier of its speed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Limit {
    /// The card's own speed.
    Card,
    /// The card's memory.
    Vram,
    /// The PC's RAM.
    Ram,
}

/// The family of a card, for which upscaling and frame generation it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Family {
    /// An NVIDIA RTX of that series (20, 30, 40, 50): DLSS.
    Rtx(u32),
    /// Any other card: no DLSS.
    Other,
}

/// What the tuning found and the settings it picked.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Tuning {
    pub card: String,
    pub vram_mb: Option<u64>,
    pub ram_gb: Option<u64>,
    pub family: Family,
    /// The card's speed (an RTX 3050: 5).
    pub speed: f32,
    pub tier: Tier,
    pub limit: Limit,
    pub console: Console,
    /// The F1 menu's settings, in the menu's order of importance.
    pub settings: Vec<(String, String)>,
}

/// The card's speed by its name, about an RTX 3050 (desktop) as 5; `None` for a name it does
/// not know. Rough figures from the cards' 3D benchmark scores, enough to tell the tiers apart.
pub fn speed(name: &str) -> Option<f32> {
    let n = name.to_ascii_lowercase();
    let laptop = n.contains("laptop") || n.contains("mobile") || n.contains("max-q") || n.contains("max-p");
    let ti = n.contains(" ti") || n.contains("ti]") || n.ends_with("ti");
    let up = |s: f32| s * if ti { 1.12 } else { 1.0 } * if n.contains("super") { 1.1 } else { 1.0 } * if laptop { 0.7 } else { 1.0 };
    let number = |after: &str| -> Option<u32> {
        let i = n.find(after)? + after.len();
        let digits: String = n[i..].trim_start().chars().take_while(char::is_ascii_digit).collect();
        digits.parse().ok()
    };
    if let Some(m) = number("rtx") {
        let (generation, model) = (m / 1000, m % 100);
        let base = match model {
            50 => 5.0,
            60 => 7.0,
            70 => 10.5,
            80 => 13.5,
            90 => 16.0,
            _ => return None,
        };
        let by = match generation {
            2 => 0.8,
            3 => 1.0,
            4 => 1.25,
            5 => 1.5,
            _ => return None,
        };
        return Some(up(base * by));
    }
    if let Some(m) = number("gtx") {
        return Some(up(match m {
            1650 => 3.0,
            1660 => 4.0,
            1060 => 3.0,
            1070 => 4.0,
            1080 => 5.0,
            _ => 2.0,
        }));
    }
    if let Some(m) = number("rx") {
        let xt = n.contains("xt");
        // RX 6600 / 7800: the hundreds; RX 9070: the tens (AMD's numbering since the RX 9000).
        let generation = m / 1000;
        let model = if generation >= 9 { m % 100 / 10 } else { m % 1000 / 100 };
        let base = match model {
            4 => 2.5,
            5 => 3.5,
            6 => 5.5,
            7 => 8.0,
            8 => 10.5,
            9 => 12.5,
            _ => return None,
        };
        let by = match generation {
            5 => 0.45,
            6 => 1.0,
            7 => 1.2,
            9 => 1.5,
            _ => return None,
        };
        return Some(base * by * if xt { 1.12 } else { 1.0 } * if laptop { 0.7 } else { 1.0 });
    }
    for (arc, s) in [("a310", 2.0), ("a380", 3.0), ("a580", 5.0), ("a750", 6.0), ("a770", 7.0), ("b570", 6.5), ("b580", 7.5)] {
        if n.contains(arc) {
            return Some(s);
        }
    }
    None
}

/// The card's family by its vendor and name.
pub fn family(vendor: Vendor, name: &str) -> Family {
    let n = name.to_ascii_lowercase();
    match n.find("rtx") {
        Some(i) if vendor == Vendor::Nvidia => {
            let digits: String = n[i + 3..].trim_start().chars().take_while(char::is_ascii_digit).collect();
            digits.parse::<u32>().ok().map(|m| m / 1000).filter(|g| (2..=9).contains(g)).map_or(Family::Other, |g| Family::Rtx(g * 10))
        }
        _ => Family::Other,
    }
}

/// The tier of a card's speed, before what holds it back.
fn tier_of(speed: f32) -> Tier {
    match speed {
        s if s < 4.0 => Tier::Minimum,
        s if s < 8.0 => Tier::Low,
        s if s < 12.0 => Tier::Medium,
        s if s < 18.0 => Tier::High,
        _ => Tier::Ultra,
    }
}

/// The highest tier a card's memory has room for.
fn vram_cap(mb: u64) -> Tier {
    match mb {
        m if m < 6 * 1024 - 256 => Tier::Minimum,
        m if m < 10 * 1024 - 256 => Tier::Low,
        m if m < 16 * 1024 - 256 => Tier::Medium,
        m if m < 20 * 1024 - 256 => Tier::High,
        _ => Tier::Ultra,
    }
}

/// The highest tier the PC's RAM has room for.
fn ram_cap(gb: u64) -> Tier {
    match gb {
        g if g < 7 => Tier::Minimum,
        g if g < 12 => Tier::Low,
        g if g < 28 => Tier::Medium,
        _ => Tier::Ultra,
    }
}

/// The tuning for a card: its name, vendor, memory (MB), whether it is integrated, and the PC's
/// RAM (GB).
pub fn tune(card: &str, vendor: Vendor, integrated: bool, vram_mb: Option<u64>, ram_gb: Option<u64>) -> Tuning {
    let family = family(vendor, card);
    let speed = if integrated { 1.0 } else { speed(card).unwrap_or(4.0) };
    let mut tier = tier_of(speed);
    let mut limit = Limit::Card;
    if let Some(cap) = vram_mb.map(vram_cap).filter(|c| *c < tier) {
        (tier, limit) = (cap, Limit::Vram);
    }
    if let Some(cap) = ram_gb.map(ram_cap).filter(|c| *c < tier) {
        (tier, limit) = (cap, Limit::Ram);
    }
    let (console, settings) = settings_for(tier, family);
    Tuning { card: card.to_owned(), vram_mb, ram_gb, family, speed, tier, limit, console, settings }
}

/// A tier's settings for a family of card.
fn settings_for(tier: Tier, family: Family) -> (Console, Vec<(String, String)>) {
    let rtx = matches!(family, Family::Rtx(_));
    let series_x = tier >= Tier::High;
    let console = if series_x { Console::SeriesX } else { Console::SeriesS };
    // Series S: the picture's size, and with DLSS the mode it goes with. Series X: the size it
    // draws at and the DLSS mode over it.
    let (s_res, dlss) = match (tier, rtx) {
        (_, false) => ("720", "off"),
        (Tier::Minimum, _) => ("360", "ultraperformance"),
        (Tier::Low, _) => ("540", "performance"),
        (Tier::Medium, _) => ("626", "balanced"),
        (Tier::High, _) => ("720", "balanced"),
        (Tier::Ultra, _) => ("720", "quality"),
    };
    let res = if tier == Tier::Ultra { "1440" } else { "1080to1440" };
    let fps = match tier {
        Tier::Minimum | Tier::Low => "30",
        Tier::Medium => "60",
        Tier::High | Tier::Ultra => "120",
    };
    // Frame generation: only from High (it doubles a frame rate that is already playable, and
    // takes 1.5 to 2 GB of the card's memory), and only with DLSS's upscaling.
    let (framegen, fg_type) = match family {
        Family::Rtx(g) if g >= 40 && tier >= Tier::High => (if g >= 50 && tier == Tier::Ultra { "3" } else { "2" }, "dlss"),
        Family::Rtx(_) if tier >= Tier::High => ("2", "fsr"),
        Family::Rtx(g) if g >= 40 => ("0", "dlss"),
        Family::Rtx(_) => ("0", "fsr"),
        Family::Other => ("0", "auto"),
    };
    let on = |b: bool| if b { "1" } else { "" }.to_owned();
    let mut s: Vec<(String, String)> = vec![
        ("VICTORY_MENU_CONSOLE".into(), console.arg().into()),
        ("VICTORY_MENU_S_RES".into(), s_res.into()),
        ("VICTORY_MENU_RES".into(), res.into()),
        ("VICTORY_MENU_DLSS".into(), dlss.into()),
        ("VICTORY_MENU_FPS".into(), fps.into()),
        ("VICTORY_MENU_FRAMEGEN".into(), framegen.into()),
        ("VICTORY_MENU_FG_TYPE".into(), fg_type.into()),
        ("VICTORY_MOVIE_GATE".into(), on(framegen != "0")),
        // A mod NVIDIA does not support: never turned on for the player.
        ("VICTORY_MFG_UNLOCKER".into(), String::new()),
        ("VICTORY_FORCE_MFG_RTX40".into(), String::new()),
        // Ray tracing: more card memory and time; from High.
        ("VICTORY_BVH_BUILDER".into(), on(tier >= Tier::High)),
        // A texture still loading is shown as it is, not waited for: fewer stalls.
        ("VICTORY_TEXTURE_NO_WAIT".into(), on(tier <= Tier::Medium)),
    ];
    if rtx {
        s.push(("VICTORY_DLSS_PRESET".into(), "auto".into()));
    }
    (console, s)
}

/// The card's memory in MB: amdgpu's in sysfs, NVIDIA's from `nvidia-smi`.
pub fn vram_mb(card: &Gpu) -> Option<u64> {
    let sys = std::path::Path::new("/sys/bus/pci/devices").join(&card.slot).join("mem_info_vram_total");
    if let Some(bytes) = std::fs::read_to_string(sys).ok().and_then(|s| s.trim().parse::<u64>().ok()) {
        return Some(bytes >> 20);
    }
    if card.vendor != Vendor::Nvidia {
        return None;
    }
    let out = std::process::Command::new("nvidia-smi").args(["--query-gpu=pci.bus_id,memory.total", "--format=csv,noheader,nounits"]).output().ok()?;
    let slot = card.slot.to_ascii_lowercase();
    let bus = slot.split_once(':').map_or(slot.as_str(), |(_, b)| b);
    String::from_utf8_lossy(&out.stdout).lines().find_map(|l| {
        let (id, mb) = l.split_once(',')?;
        id.trim().to_ascii_lowercase().ends_with(bus).then(|| mb.trim().parse().ok()).flatten()
    })
}

/// The tuning for the card that runs this configuration's game (`[gpu] device`).
pub fn for_config(cfg: &Config) -> Option<Tuning> {
    let gpus = gpu::list();
    let card = match gpu::choose(&cfg.gpu.device, &gpus) {
        gpu::Choice::Gpu(g) => g.clone(),
        _ => gpu::pick_auto(&gpus)?.clone(),
    };
    let ram = crate::memguard::ram_for_run().or_else(ram_now).map(|b| (b + crate::memguard::GIB / 2) / crate::memguard::GIB);
    // pci.ids names the chip too (`GA107 [GeForce RTX 3050]`): the part in brackets is the card.
    let name = card.name.rsplit_once('[').and_then(|(_, n)| n.strip_suffix(']')).map_or(card.name.clone(), |n| format!("{} {n}", card.vendor.label()));
    Some(tune(&name, card.vendor, card.integrated, vram_mb(&card), ram))
}

/// The PC's RAM in bytes, from /proc/meminfo.
fn ram_now() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kib: u64 = text.lines().find(|l| l.starts_with("MemTotal:"))?.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib * 1024)
}

/// Writes a tuning's settings into the F1 menu's file and sets the configuration's console.
pub fn apply(cfg: &mut Config, tuning: &Tuning) -> std::io::Result<()> {
    let file = crate::victory_menu::settings_file(cfg);
    for (var, value) in &tuning.settings {
        crate::victory_menu::write(&file, var, value)?;
    }
    cfg.backend.console = tuning.console;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get<'a>(t: &'a Tuning, var: &str) -> &'a str {
        t.settings.iter().find(|(k, _)| k == var).map_or("-", |(_, v)| v.as_str())
    }

    #[test]
    fn an_rtx_3050_on_16_gb_is_low_series_s_at_540_with_dlss() {
        let t = tune("NVIDIA GeForce RTX 3050", Vendor::Nvidia, false, Some(8192), Some(16));
        assert_eq!((t.family, t.tier, t.limit, t.console), (Family::Rtx(30), Tier::Low, Limit::Card, Console::SeriesS));
        assert_eq!((get(&t, "VICTORY_MENU_S_RES"), get(&t, "VICTORY_MENU_DLSS")), ("540", "performance"));
        assert_eq!((get(&t, "VICTORY_MENU_FPS"), get(&t, "VICTORY_MENU_FRAMEGEN"), get(&t, "VICTORY_MENU_FG_TYPE")), ("30", "0", "fsr"));
        assert_eq!(get(&t, "VICTORY_BVH_BUILDER"), "");
    }

    #[test]
    fn memory_holds_a_fast_card_back() {
        let t = tune("NVIDIA GeForce RTX 4060 Ti", Vendor::Nvidia, false, Some(8188), Some(32));
        assert_eq!((t.tier, t.limit), (Tier::Low, Limit::Vram), "8 GB of card memory");
        let t = tune("NVIDIA GeForce RTX 4080", Vendor::Nvidia, false, Some(16376), Some(16));
        assert_eq!((t.tier, t.limit), (Tier::Medium, Limit::Ram), "16 GB of RAM");
        let t = tune("NVIDIA GeForce RTX 4080", Vendor::Nvidia, false, Some(16376), Some(32));
        assert_eq!((t.tier, t.console), (Tier::High, Console::SeriesX));
        assert_eq!((get(&t, "VICTORY_MENU_FRAMEGEN"), get(&t, "VICTORY_MENU_FG_TYPE"), get(&t, "VICTORY_MOVIE_GATE")), ("2", "dlss", "1"));
    }

    #[test]
    fn the_fastest_cards_are_ultra() {
        let t = tune("NVIDIA GeForce RTX 5090", Vendor::Nvidia, false, Some(32607), Some(64));
        assert_eq!((t.tier, get(&t, "VICTORY_MENU_RES"), get(&t, "VICTORY_MENU_DLSS"), get(&t, "VICTORY_MENU_FRAMEGEN")), (Tier::Ultra, "1440", "quality", "3"));
    }

    #[test]
    fn a_card_without_dlss_stays_at_720_without_frame_generation() {
        let t = tune("AMD Radeon RX 7800 XT", Vendor::Amd, false, Some(16368), Some(32));
        assert_eq!((t.family, t.tier, t.console), (Family::Other, Tier::High, Console::SeriesX));
        assert_eq!((get(&t, "VICTORY_MENU_S_RES"), get(&t, "VICTORY_MENU_DLSS"), get(&t, "VICTORY_MENU_FRAMEGEN")), ("720", "off", "0"));
        assert_eq!(get(&t, "VICTORY_DLSS_PRESET"), "-", "no DLSS model to pick");
        let t = tune("Intel UHD Graphics 770", Vendor::Intel, true, None, Some(16));
        assert_eq!(t.tier, Tier::Minimum);
    }

    #[test]
    fn card_speeds_by_name() {
        assert_eq!(speed("NVIDIA GeForce RTX 3050"), Some(5.0));
        assert!(speed("NVIDIA GeForce RTX 3060 Laptop GPU").unwrap() < speed("NVIDIA GeForce RTX 3060").unwrap());
        assert!(speed("NVIDIA GeForce RTX 3060 Ti").unwrap() > speed("NVIDIA GeForce RTX 3060").unwrap());
        assert!(speed("AMD Radeon RX 9070 XT").unwrap() > speed("AMD Radeon RX 6600").unwrap());
        assert_eq!(family(Vendor::Nvidia, "NVIDIA GeForce GTX 1660"), Family::Other);
        assert_eq!(family(Vendor::Nvidia, "NVIDIA GeForce RTX 2060"), Family::Rtx(20));
        assert_eq!(speed("Some Card"), None);
    }

    #[test]
    fn applying_writes_the_menu_and_the_console() {
        let h = crate::testutil::TempHome::new();
        let mut cfg = Config::default();
        cfg.runner.prefix = Some(h.path().join("pfx"));
        let t = tune("NVIDIA GeForce RTX 3050", Vendor::Nvidia, false, Some(8192), Some(16));
        apply(&mut cfg, &t).unwrap();
        assert_eq!(cfg.backend.console, Console::SeriesS);
        let saved = crate::victory_menu::parse(&std::fs::read_to_string(crate::victory_menu::settings_file(&cfg)).unwrap());
        assert!(saved.contains(&("VICTORY_MENU_S_RES".into(), "540".into())));
        assert!(saved.contains(&("VICTORY_MENU_FPS".into(), "30".into())));
    }
}
