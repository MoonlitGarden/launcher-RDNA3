//! The launcher's configuration (`~/.config/sixlauncher/config.toml`).
//!
//! The same structure travels as JSON between the window and the core, so the
//! window edits exactly what the file holds.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::paths;
use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackendKind {
    /// VIctory: VIctory-NVIDIA's build on NVIDIA cards, VIctory-AMD's on AMD (the default).
    /// An older configuration's other backend name reads as VIctory.
    #[default]
    #[serde(alias = "scarlett")]
    Victory,
    /// XCL, from LinuxCL (GDK titles in general).
    Xcl,/// An externally managed launch script.
    Custom,
}

impl BackendKind {
    pub const ALL: [BackendKind; 2] = [BackendKind::Victory, BackendKind::Xcl];

    pub fn name(self) -> &'static str {
        match self {
            BackendKind::Victory => "victory",
            BackendKind::Xcl => "xcl",
            BackendKind::Custom => "custom",
        }
    }
    pub const SELECTABLE: [BackendKind; 3] = [
        BackendKind::Victory,
        BackendKind::Xcl,
        BackendKind::Custom,
    ];

    /// The backend `name` names (`victory`, `xcl`).
    pub fn from_name(name: &str) -> Option<BackendKind> {
        BackendKind::SELECTABLE
        .into_iter()
        .find(|k| k.name() == name)
    }

    /// How the backend is called in messages.
    pub fn display(self) -> &'static str {
        match self {
            BackendKind::Victory => "VIctory",
            BackendKind::Xcl => "XCL",
            BackendKind::Custom => "Custom Script",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunnerKind {
    /// A Proton / GE-Proton folder: ships vkd3d-proton. Linux only.
    Proton,
    /// A wine binary: with vkd3d-proton copied into the prefix on Linux, or a Wine with
    /// D3DMetal (CrossOver, the Game Porting Toolkit) on macOS.
    Wine,
    /// No compatibility layer: on Windows the backend's Windows build runs directly, with the
    /// system's own D3D12. Windows only.
    Native,
}

/// Proton on Linux; Wine on macOS, where Proton does not exist; native on Windows.
impl Default for RunnerKind {
    fn default() -> Self {
        if cfg!(windows) {
            RunnerKind::Native
        } else if cfg!(target_os = "macos") {
            RunnerKind::Wine
        } else {
            RunnerKind::Proton
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Console {
    #[default]
    SeriesX,
    SeriesS,
}

impl Console {
    pub fn arg(self) -> &'static str {
        match self {
            Console::SeriesX => "series-x",
            Console::SeriesS => "series-s",
        }
    }
}

/// What VIctory does when the title calls an import it does not implement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Unimplemented {
    #[default]
    Trap,
    Zero,
}

impl Unimplemented {
    pub fn arg(self) -> &'static str {
        match self {
            Unimplemented::Trap => "trap",
            Unimplemented::Zero => "zero",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GameSection {
    /// The unpacked folder of a game you own (the one with MicrosoftGame.config).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
    /// The title's executable, relative to `dir`; default: from MicrosoftGame.config.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exe: Option<String>,
    pub args: Vec<String>,
    /// Check the executable's SHA-256 against the known one (integrity.rs) when the folder
    /// changes and before playing. On by default.
    pub verify: bool,
}

impl Default for GameSection {
    fn default() -> Self {
        GameSection { dir: None, exe: None, args: Vec::new(), verify: true }
    }
}

/// How the game's window opens (VICTORY_WINDOW_MODE). F11 toggles borderless full screen in
/// every mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowMode {
    /// As the game makes it, shrunk to the screen (and to `[window] max`).
    #[default]
    Windowed,
    /// Maximized over the work area: the taskbar and panels stay visible.
    Maximized,
    /// Borderless fullscreen over its monitor.
    Borderless,
}

/// The game's window (`[window]`; an older configuration's window settings are read into it
/// when this section is missing, [`Config::from_toml`]).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WindowSection {
    /// How the game's window opens.
    pub mode: WindowMode,
    /// Windowed: the largest size, `WIDTHxHEIGHT` (VICTORY_WINDOW_MAX); empty: the screen.
    pub max: String,
    /// Let the game's window stay above every other window when the game asks for it
    /// (VICTORY_WINDOW_TOPMOST). Off: other programs can come in front of it.
    pub always_on_top: bool,
}

/// `WIDTHxHEIGHT` as a size; None for anything else, a zero or a size Windows cannot take.
pub fn window_size(text: &str) -> Option<(u32, u32)> {
    let (w, h) = text.trim().split_once(['x', 'X'])?;
    let (w, h): (u32, u32) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    (w > 0 && h > 0 && w <= i32::MAX as u32 && h <= i32::MAX as u32).then_some((w, h))
}


#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BackendSection {
    /// The backend picked for this machine's card at every load ([`Config::pick_backend`]):
    /// VIctory, whose build follows the card (VIctory-NVIDIA on NVIDIA, VIctory-AMD on AMD:
    /// `update::host_card`). On unless the player picks one by hand.
    pub auto: bool,
    pub kind: BackendKind,
    /// victory.exe or xcl.exe: the backend's Windows build.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exe: Option<PathBuf>,
    pub console: Console,
    pub unimplemented: Unimplemented,
    /// XCL: DXC's bin/x64 (dxcompiler.dll, dxil.dll).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dxc_dir: Option<PathBuf>,
    /// XCL: a folder with opus.dll.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opus_dir: Option<PathBuf>,
}

impl Default for BackendSection {
    fn default() -> Self {
        BackendSection {
            auto: true,
            kind: BackendKind::default(),
            exe: None,
            console: Console::default(),
            unimplemented: Unimplemented::default(),
            dxc_dir: None,
            opus_dir: None,
        }
    }
}

/// The backend for a card of `vendor` (None: no card found): VIctory on every card, its build
/// VIctory-NVIDIA's on NVIDIA and VIctory-AMD's on AMD.
pub fn backend_for(_vendor: Option<crate::gpu::Vendor>) -> BackendKind {
    // VIctory on every card: VIctory-NVIDIA's build on NVIDIA, VIctory-AMD's on AMD (the builder
    // says each build's `card`).
    BackendKind::Victory
}
/// Configuration for an externally managed launch script.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CustomSection {
    /// Absolute path to the launch script.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub script: Option<PathBuf>,

    /// Arguments passed directly to the script.
    pub args: Vec<String>,

    /// Working directory for the script.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub working_dir: Option<PathBuf>,
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RunnerSection {
    pub kind: RunnerKind,
    /// A Proton folder, or the wine binary.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prefix: Option<PathBuf>,
    /// Wine: an unpacked vkd3d-proton release.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vkd3d_dir: Option<PathBuf>,
}

/// The vendor preset of variables a run gets (see [`crate::gpu::preset`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GpuProfile {
    /// The preset of the GPU that runs the game.
    #[default]
    Auto,
    Off,
    Nvidia,
    Amd,
    Intel,
}

impl GpuProfile {
    pub fn name(self) -> &'static str {
        match self {
            GpuProfile::Auto => "auto",
            GpuProfile::Off => "off",
            GpuProfile::Nvidia => "nvidia",
            GpuProfile::Amd => "amd",
            GpuProfile::Intel => "intel",
        }
    }
}

fn auto() -> String {
    crate::gpu::DEVICE_AUTO.into()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GpuSection {
    /// Which GPU runs the game: `auto` (a dedicated one when there is one), `system`
    /// (no change), or a PCI address such as `0000:01:00.0`.
    pub device: String,
    pub profile: GpuProfile,
}

impl Default for GpuSection {
    fn default() -> Self {
        GpuSection { device: auto(), profile: GpuProfile::Auto }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PerformanceSection {
    /// MangoHud's overlay (FPS, frame time, GPU / CPU load).
    pub mangohud: bool,
    /// MANGOHUD_CONFIG; default: [`crate::perf::MANGOHUD_DEFAULT`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mangohud_config: Option<String>,
    /// A frame rate cap, through MangoHud.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fps_limit: Option<u32>,
    /// Feral's GameMode, through gamemoderun.
    pub gamemode: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DirsSection {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache: Option<PathBuf>,
}

/// Which desktop notifications the window sends (see [`crate::notify`]). All are on until
/// the player turns one off.
/// (Not `deny_unknown_fields`: older files still have a `race` switch, now gone.)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationsSection {
    /// A new build of VIctory or XCL is published.
    pub runtimes: bool,
    /// A new version of SixLauncher is released.
    pub app: bool,
}

impl Default for NotificationsSection {
    fn default() -> Self {
        NotificationsSection { runtimes: true, app: true }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub game: GameSection,
    pub backend: BackendSection,
    pub custom: CustomSection,
    /// The game's window.
    pub window: WindowSection,
    /// An older configuration's backend section, read once for its window settings
    /// ([`Config::from_toml`]) and not written back.
    #[serde(rename = "scarlett", skip_serializing)]
    legacy_scarlett: Option<toml::Table>,
    pub runner: RunnerSection,
    pub dirs: DirsSection,
    pub gpu: GpuSection,
    pub performance: PerformanceSection,
    pub notifications: NotificationsSection,
    /// Extra environment variables for the run (VICTORY_LOG, DXVK_HUD, ...).
    pub env: BTreeMap<String, String>,
}

fn opt(p: &Option<PathBuf>) -> Option<PathBuf> {
    p.as_deref().filter(|p| !p.as_os_str().is_empty()).map(paths::expand)
}

impl Config {
pub fn custom_script(&self) -> Option<PathBuf> {
    opt(&self.custom.script)
}

pub fn custom_working_dir(&self) -> Option<PathBuf> {
    opt(&self.custom.working_dir).or_else(|| {
        self.custom_script()
            .and_then(|script| script.parent().map(Path::to_path_buf))
    })
}
    pub fn game_dir(&self) -> Option<PathBuf> {
        opt(&self.game.dir)
    }

    /// With `backend.auto`: the backend for the card the game runs on (`[gpu] device`, else the
    /// one `auto` picks) and, when it changes, its installed build. `installed` gives that
    /// build's executable for a backend, if one is installed.
    pub fn pick_backend(&mut self, gpus: &[crate::gpu::Gpu], installed: impl Fn(BackendKind) -> Option<PathBuf>) {
        if !self.backend.auto || self.backend.kind == BackendKind::Custom {
            return;
        }
        let vendor = match crate::gpu::choose(&self.gpu.device, gpus) {
            crate::gpu::Choice::Gpu(g) => Some(g.vendor),
            _ => crate::gpu::pick_auto(gpus).map(|g| g.vendor),
        };
        let kind = backend_for(vendor);
        if kind != self.backend.kind || self.backend_exe().is_none() {
            self.backend.kind = kind;
            if let Some(exe) = installed(kind) {
                self.backend.exe = Some(exe);
            }
        }
    }

    pub fn backend_exe(&self) -> Option<PathBuf> {
        opt(&self.backend.exe)
    }

    pub fn runner_path(&self) -> Option<PathBuf> {
        opt(&self.runner.path)
    }

    pub fn vkd3d_dir(&self) -> Option<PathBuf> {
        opt(&self.runner.vkd3d_dir)
    }

    pub fn dxc_dir(&self) -> Option<PathBuf> {
        opt(&self.backend.dxc_dir)
    }

    pub fn opus_dir(&self) -> Option<PathBuf> {
        opt(&self.backend.opus_dir)
    }

    pub fn prefix(&self) -> PathBuf {
        opt(&self.runner.prefix).unwrap_or_else(|| {
            paths::data_dir().join(match self.runner.kind {
                RunnerKind::Proton => "compatdata",
                RunnerKind::Wine | RunnerKind::Native => "prefix",
            })
        })
    }

    pub fn data_dir(&self) -> PathBuf {
        opt(&self.dirs.data).unwrap_or_else(|| paths::data_dir().join(self.backend.kind.name()).join("data"))
    }

    pub fn cache_dir(&self) -> PathBuf {
        opt(&self.dirs.cache).unwrap_or_else(|| paths::cache_dir().join(self.backend.kind.name()))
    }

    pub fn from_toml(text: &str) -> Result<Self> {
        let mut cfg: Config = toml::from_str(text).map_err(|e| Error::Config(format!("configuration: {e}")))?;
        if let Some(old) = cfg.legacy_scarlett.take()
            && !text.lines().any(|l| l.trim() == "[window]")
        {
            if let Some(mode) = old.get("window_mode").and_then(|v| v.as_str()) {
                cfg.window.mode = toml::Value::String(mode.into()).try_into().unwrap_or_default();
            }
            if let Some(max) = old.get("window_max").and_then(|v| v.as_str()) {
                cfg.window.max = max.to_owned();
            }
            if let Some(top) = old.get("always_on_top").and_then(|v| v.as_bool()) {
                cfg.window.always_on_top = top;
            }
        }
        Ok(cfg)
    }

    pub fn to_toml(&self) -> Result<String> {
        let body = toml::to_string_pretty(self).map_err(|e| Error::Config(e.to_string()))?;
        Ok(format!("# SixLauncher configuration. The launcher writes it; edit freely.\n\n{body}"))
    }
}

pub fn load_from(path: &Path) -> Result<Config> {
    if !path.is_file() {
        return Ok(Config::default());
    }
    Config::from_toml(&fs::read_to_string(path)?)
}

pub fn load() -> Result<Config> {
    let mut cfg = load_from(&paths::config_file())?;
    // (Not in tests: their results would follow the card of the PC they run on.)
    if cfg!(test) {
        return Ok(cfg);
    }
    cfg.pick_backend(&crate::gpu::list(), |kind| {
        let exe = crate::update::install_dir(kind).join(crate::update::exe_name(kind));
        exe.is_file().then_some(exe)
    });
    Ok(cfg)
}

pub fn save_to(cfg: &Config, path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, cfg.to_toml()?)?;
    Ok(())
}

pub fn save(cfg: &Config) -> Result<PathBuf> {
    let path = paths::config_file();
    save_to(cfg, &path)?;
    Ok(path)
}

/// The backend a file name suggests: `victory.exe` or `xcl.exe`.
pub fn guess_backend(exe: &Path) -> Option<BackendKind> {
    let name = exe.file_name()?.to_string_lossy().to_lowercase();
    BackendKind::ALL.into_iter().find(|k| name.starts_with(k.name()))
}

#[cfg(test)]
mod tests {
#[test]
fn custom_script_configuration_loads() {
    let cfg = Config::from_toml(
        r#"
[custom]
script = "/tmp/example/run.sh"
args = ["start", "--verbose"]
working_dir = "/tmp/example"
"#,
    ).unwrap();

    assert_eq!(
        cfg.custom_script(),
        Some(PathBuf::from("/tmp/example/run.sh"))
    );

    assert_eq!(
        cfg.custom.args,
        vec!["start", "--verbose"]
    );

    assert_eq!(
        cfg.custom_working_dir(),
        Some(PathBuf::from("/tmp/example"))
    );
}
#[test]
fn custom_working_dir_defaults_to_script_parent() {
    let mut cfg = Config::default();

    cfg.custom.script = Some(
        PathBuf::from("/tmp/example/run.sh")
    );

    assert_eq!(
        cfg.custom_working_dir(),
        Some(PathBuf::from("/tmp/example"))
    );
}
#[test]
fn custom_configuration_round_trip() {
    let mut cfg = Config::default();

    cfg.custom.script = Some(
        PathBuf::from("/tmp/example/run.sh")
    );

    cfg.custom.args = vec!["start".into()];

    let text = cfg.to_toml().unwrap();
    let restored = Config::from_toml(&text).unwrap();

    assert_eq!(restored.custom, cfg.custom);
}
    use super::*;
    use crate::testutil::TempHome;

    #[test]
    fn round_trip() {
        let mut cfg = Config::default();
        cfg.game.dir = Some("/g/My \"Game\"".into());
        cfg.game.args = vec!["-a".into(), "b c".into()];
        cfg.backend.kind = BackendKind::Xcl;
        cfg.backend.exe = Some("/b/xcl.exe".into());
        cfg.backend.console = Console::SeriesS;
        cfg.backend.dxc_dir = Some("/dxc".into());
        cfg.runner.kind = RunnerKind::Wine;
        cfg.runner.vkd3d_dir = Some("/v".into());
        cfg.env.insert("VICTORY_LOG".into(), "info".into());
        cfg.gpu = GpuSection { device: "0000:01:00.0".into(), profile: GpuProfile::Nvidia };
        cfg.performance = PerformanceSection { mangohud: true, mangohud_config: None, fps_limit: Some(60), gamemode: true };
        cfg.notifications.runtimes = false;
        let text = cfg.to_toml().unwrap();
        assert_eq!(Config::from_toml(&text).unwrap(), cfg);
        assert!(text.contains("console = \"series-s\""), "{text}");
        assert!(text.contains("[gpu]\ndevice = \"0000:01:00.0\"\nprofile = \"nvidia\""), "{text}");
        // A file from before [gpu] and [performance] existed still loads, with the defaults.
        let old = Config::from_toml("[game]\nargs = []\n").unwrap();
        // An older file, with the `race` switch that is gone, still loads.
        assert!(!Config::from_toml("[notifications]\nrace = true\nruntimes = false\n").unwrap().notifications.runtimes);
        assert_eq!((old.gpu.device.as_str(), old.performance.gamemode), ("auto", false));
    }

    #[test]
    fn bad_values_are_refused() {
        assert!(Config::from_toml("[backend]\nkind = \"rpcs3\"\n").is_err());
        assert!(Config::from_toml("[game\n").is_err());
        assert!(Config::from_toml("[game]\ndirr = \"/x\"\n").is_err());
    }

    #[test]
    fn missing_file_gives_defaults() {
        let h = TempHome::new();
        let cfg = load().unwrap();
        assert_eq!((cfg.backend.kind, cfg.runner.kind), (BackendKind::Victory, RunnerKind::Proton));
        assert_eq!(cfg.data_dir(), h.home().join(".local/share/sixlauncher/victory/data"));
        assert_eq!(cfg.prefix(), h.home().join(".local/share/sixlauncher/compatdata"));
        assert_eq!(cfg.notifications, NotificationsSection { runtimes: true, app: true });
    }

    #[test]
    fn the_backend_follows_the_card_unless_picked_by_hand() {
        use crate::gpu::Vendor;
        assert_eq!(backend_for(Some(Vendor::Nvidia)), BackendKind::Victory);
        assert_eq!(backend_for(Some(Vendor::Amd)), BackendKind::Victory);
        assert_eq!(backend_for(None), BackendKind::Victory);
        let mut cfg = Config::default();
        assert!(cfg.backend.auto, "on by default");
        cfg.pick_backend(&[], |k| Some(PathBuf::from(format!("/rt/{}.exe", k.name()))));
        assert_eq!((cfg.backend.kind, cfg.backend.exe.as_deref()), (BackendKind::Victory, Some(Path::new("/rt/victory.exe"))));
        cfg.backend.auto = false;
        cfg.backend.kind = BackendKind::Xcl;
        cfg.pick_backend(&[], |_| None);
        assert_eq!(cfg.backend.kind, BackendKind::Xcl, "a pick by hand stays");
    }

    #[test]
    fn notifications_default_on_and_keep_the_others() {
        let cfg = Config::from_toml("[notifications]\nruntimes = false\n").unwrap();
        assert_eq!(cfg.notifications, NotificationsSection { runtimes: false, app: true });
        // An old or unknown switch is let pass.
        assert!(Config::from_toml("[notifications]\nnews = true\n").is_ok());
    }

    #[test]
    fn guesses_backend_from_name() {
        assert_eq!(guess_backend(Path::new("/x/victory.exe")), Some(BackendKind::Victory));
        assert_eq!(guess_backend(Path::new("/x/XCL.EXE")), Some(BackendKind::Xcl));
        assert_eq!(guess_backend(Path::new("/x/scarlett.exe")), None, "no such backend");
    }

    #[test]
    fn an_older_configuration_keeps_its_window() {
        let cfg = Config::from_toml("[backend]\nkind = \"scarlett\"\n\n[scarlett]\npreset = \"look\"\nwindow_mode = \"borderless\"\nwindow_max = \"1600x900\"\nalways_on_top = true\n").unwrap();
        assert_eq!(cfg.backend.kind, BackendKind::Victory);
        assert_eq!(cfg.window, WindowSection { mode: WindowMode::Borderless, max: "1600x900".into(), always_on_top: true });
        let text = cfg.to_toml().unwrap();
        assert!(!text.contains("[scarlett]") && text.contains("[window]"), "{text}");
        assert_eq!(Config::from_toml(&text).unwrap().window, cfg.window);
        assert_eq!(guess_backend(Path::new("/x/game.exe")), None);
        assert_eq!(guess_backend(Path::new("/x/game.exe")), None);
    }
}
