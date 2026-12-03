//! SixLauncher's window (Tauri): configure, check, prepare the prefix, play, read the log,
//! update the backends and see where each effort stands. It also keeps itself up to date
//! from this repository's releases (see `app_update_check`).
//!
//! Everything it does goes through `sixlauncher-core`, the same code as the
//! `sixlauncher` command line.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_updater::UpdaterExt;
use sixlauncher_core::config::{self, Config};
use sixlauncher_core::doctor::{self, Check};
use sixlauncher_core::fixes::{self, Fix};
use sixlauncher_core::gamedir::{self, GameInfo};
use sixlauncher_core::integrity;
use sixlauncher_core::launch;
use sixlauncher_core::{gpu, notify, perf};
use sixlauncher_core::paths;
use sixlauncher_core::report;
use sixlauncher_core::prep;
use sixlauncher_core::protons::{self, Release};
use sixlauncher_core::runners::{self, ProtonInstall, Runner};
use sixlauncher_core::selfupdate;
use sixlauncher_core::update::{self, Runtimes};

/// The game the window started, if it is still running.
#[derive(Default)]
struct Running {
    child: Arc<Mutex<Option<Child>>>,
    runner: Arc<Mutex<Option<Runner>>>,
    lifecycle: Arc<Mutex<()>>,
}

#[derive(Serialize)]
struct AppState {
    config: Config,
    config_path: PathBuf,
    protons: Vec<ProtonInstall>,
    log_file: PathBuf,
    running: bool,
    /// `linux`, `macos` or `windows`: which runners the window offers.
    platform: &'static str,
}

#[derive(Serialize)]
struct Installed {
    /// The new build's executable.
    exe: Option<String>,
}

#[derive(Clone, Serialize)]
struct Progress {
    backend: config::BackendKind,
    done: u64,
    total: u64,
}

#[derive(Clone, Serialize)]
struct LogLine {
    stream: &'static str,
    line: String,
}

/// Lines a second the Log tab gets while a game runs; the launcher's own `# ...` lines always.
const UI_LINES_PER_SECOND: u32 = 20;
/// Characters of a line the Log tab shows.
const UI_LINE_MAX: usize = 600;

/// Which of the game's lines go to the window: [`UI_LINES_PER_SECOND`] in each second.
#[derive(Default)]
struct UiGate {
    second: Option<std::time::Instant>,
    sent: u32,
    dropped: u32,
}

impl UiGate {
    /// Whether `line` goes to the window now, and how many lines were held back in the second
    /// that just ended (to be said once).
    fn admit(&mut self, line: &str, now: std::time::Instant) -> (bool, u32) {
        let mut said = 0;
        if self.second.is_none_or(|s| now.duration_since(s) >= Duration::from_secs(1)) {
            said = std::mem::take(&mut self.dropped);
            self.second = Some(now);
            self.sent = 0;
        }
        let ours = line.starts_with("# ");
        if ours || self.sent < UI_LINES_PER_SECOND {
            self.sent += 1;
            (true, said)
        } else {
            self.dropped += 1;
            (false, said)
        }
    }
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[tauri::command]
fn get_state(running: State<Running>) -> Result<AppState, String> {
    Ok(AppState {
        config: config::load().map_err(err)?,
        config_path: paths::config_file(),
        protons: runners::find_protons(&paths::home()),
        log_file: launch::log_file(),
        running: running.child.lock().unwrap().is_some(),
        platform: std::env::consts::OS,
    })
}

#[tauri::command]
fn save_config(config: Config) -> Result<String, String> {
    config::save(&config).map(|p| p.display().to_string()).map_err(err)
}

/// VIctory-NVIDIA's F1 menu settings and the file they are kept in (the launcher's own page of
/// the in-game menu).
#[derive(serde::Serialize)]
struct VictoryMenu {
    file: String,
    settings: Vec<sixlauncher_core::victory_menu::Setting>,
}

#[tauri::command]
fn victory_menu(config: Config) -> VictoryMenu {
    let file = sixlauncher_core::victory_menu::settings_file(&config);
    VictoryMenu { file: file.display().to_string(), settings: sixlauncher_core::victory_menu::read(&file) }
}

/// The graphics settings for the card that runs the game (gfx_tune.rs); `None`: no card found.
#[tauri::command]
async fn gfx_tune(config: Config) -> Result<Option<sixlauncher_core::gfx_tune::Tuning>, String> {
    tauri::async_runtime::spawn_blocking(move || sixlauncher_core::gfx_tune::for_config(&config)).await.map_err(err)
}

/// Writes them into the F1 menu's file; the configuration comes back with the console they
/// picked, for the window to save.
#[tauri::command]
async fn gfx_tune_apply(config: Config) -> Result<Config, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut config = config;
        let tuning = sixlauncher_core::gfx_tune::for_config(&config).ok_or("no graphics card found")?;
        sixlauncher_core::gfx_tune::apply(&mut config, &tuning).map_err(err)?;
        Ok(config)
    })
    .await
    .map_err(err)?
}

/// Sets one of the F1 menu's settings (an empty value: unset); it applies at the game's next start.
#[tauri::command]
fn victory_menu_set(config: Config, var: String, value: String) -> Result<(), String> {
    sixlauncher_core::victory_menu::write(&sixlauncher_core::victory_menu::settings_file(&config), &var, &value).map_err(err)
}

#[tauri::command]
fn guess_backend(exe: String) -> Option<config::BackendKind> {
    config::guess_backend(&PathBuf::from(exe))
}

#[tauri::command]
async fn run_doctor(config: Config) -> Result<Vec<Check>, String> {
    tauri::async_runtime::spawn_blocking(move || doctor::run_all(&config)).await.map_err(err)
}

/// Applies the kernel-setting fixes the checks offered (by id), as root: pkexec asks for
/// the password. The window shows what each one writes before calling this, then checks again.
#[tauri::command]
async fn apply_fixes(fixes: Vec<String>) -> Result<(), String> {
    let list: Vec<Fix> = fixes.iter().map(|id| Fix::parse(id).ok_or_else(|| format!("unknown fix {id}"))).collect::<Result<_, _>>()?;
    tauri::async_runtime::spawn_blocking(move || fixes::apply(&list)).await.map_err(err)?.map_err(err)
}

/// Where the report goes unless the player picks another place.
#[tauri::command]
fn report_default_path() -> String {
    report::default_path().display().to_string()
}

/// Writes the .zip for the backends' developers: checks, configuration, system, and the
/// logs of the launcher, Proton, vkd3d-proton and the backend.
#[tauri::command]
async fn export_report(app: AppHandle, config: Config, path: String) -> Result<report::Written, String> {
    let version = app.package_info().version.to_string();
    let dest = paths::expand(&PathBuf::from(path));
    tauri::async_runtime::spawn_blocking(move || report::write(&config, &version, &dest)).await.map_err(err)?.map_err(err)
}

#[tauri::command]
fn game_info(dir: String) -> Result<GameInfo, String> {
    gamedir::inspect(&paths::expand(&PathBuf::from(dir))).map_err(err)
}

/// Game folders found in the home folder and on mounted disks (up to 25 s), each with what
/// its MicrosoftGame.config says.
#[tauri::command]
async fn find_games() -> Vec<GameInfo> {
    let found = gamedir::search(&gamedir::search_starts(&paths::home()), std::time::Instant::now() + gamedir::SEARCH_LIMIT);
    found.iter().filter_map(|d| gamedir::inspect(d).ok()).collect()
}

/// The game's executable against the known SHA-256 (integrity.rs), always checked; `None` when
/// there is no game folder yet.
#[tauri::command]
async fn verify_game(config: Config) -> Result<Option<integrity::Verdict>, String> {
    let Some(dir) = config.game_dir() else { return Ok(None) };
    tauri::async_runtime::spawn_blocking(move || {
        let exe = gamedir::inspect(&dir).and_then(|info| gamedir::resolve_exe(&info))?;
        integrity::verify(&exe).map(Some)
    })
    .await
    .map_err(err)?
    .map_err(err)
}

/// Any file (the game's .zip) against the known SHA-256 values.
#[tauri::command]
async fn verify_file(path: String) -> Result<integrity::Verdict, String> {
    let path = paths::expand(&PathBuf::from(path));
    tauri::async_runtime::spawn_blocking(move || integrity::verify(&path)).await.map_err(err)?.map_err(err)
}

#[tauri::command]
async fn setup_prefix(config: Config) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut lines = Vec::new();
        Runner::from_config(&config).and_then(|r| r.setup(&mut |l| lines.push(l))).map_err(err)?;
        Ok(lines)
    })
    .await
    .map_err(err)?
}

/// The installed and the newest builds of VIctory and XCL (the `runtimes` release), with
/// the repository each comes from, its VirusTotal result, the tracker's pick and the
/// builds kept from earlier updates. Offline, only what is installed (`offline` says why).
#[tauri::command]
async fn runtime_status() -> Result<Runtimes, String> {
    tauri::async_runtime::spawn_blocking(update::status_or_local).await.map_err(err)
}

/// Puts back a build an earlier update replaced; the one in use is kept in its place.
#[tauri::command]
async fn runtime_rollback(running: State<'_, Running>, backend: config::BackendKind, id: String) -> Result<String, String> {
    if running.child.lock().unwrap().is_some() {
        return Err("stop the game before changing its runtime".into());
    }
    tauri::async_runtime::spawn_blocking(move || update::rollback(backend, &id).map(|p| p.display().to_string()))
        .await
        .map_err(err)?
        .map_err(err)
}

/// Every Proton found: Steam's and the ones the launcher downloaded.
#[tauri::command]
fn list_protons() -> Vec<ProtonInstall> {
    runners::find_protons(&paths::home())
}

/// GE-Proton releases on GitHub, marking the ones already downloaded.
#[tauri::command]
async fn proton_available() -> Result<Vec<Release>, String> {
    tauri::async_runtime::spawn_blocking(protons::available).await.map_err(err)?.map_err(err)
}

#[derive(Clone, Serialize)]
struct ProtonProgress {
    name: String,
    done: u64,
    total: u64,
}

/// Downloads a GE-Proton release, checks its size and SHA-512 and unpacks it into the
/// launcher's folder. Progress arrives as `proton-progress` events.
#[tauri::command]
async fn proton_install(app: AppHandle, name: String) -> Result<ProtonInstall, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut last = 0u64;
        let label = name.clone();
        protons::install(&name, &mut |done, total| {
            if done == total || done - last >= total / 100 {
                last = done;
                let _ = app.emit("proton-progress", ProtonProgress { name: label.clone(), done, total });
            }
        })
    })
    .await
    .map_err(err)?
    .map_err(err)
}

/// Deletes a Proton the launcher downloaded (never Steam's, never the one in use).
#[tauri::command]
async fn proton_remove(running: State<'_, Running>, name: String, config: Config) -> Result<(), String> {
    if running.child.lock().unwrap().is_some() {
        return Err("stop the game before removing a Proton".into());
    }
    tauri::async_runtime::spawn_blocking(move || protons::remove(&name, &config)).await.map_err(err)?.map_err(err)
}

/// Downloads, checks and installs a build of `backend`: the archive `file` from the list of
/// published builds, or the best one. The builder's VirusTotal result ships with the build and
/// `update::install` refuses a flagged one. Progress arrives as `runtime-progress` events.
#[tauri::command]
async fn install_runtime(
    app: AppHandle,
    running: State<'_, Running>,
    backend: config::BackendKind,
    file: Option<String>,
) -> Result<Installed, String> {
    if running.child.lock().unwrap().is_some() {
        return Err("stop the game before updating its runtime".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let mut last = 0u64;
        let mut progress = |done: u64, total: u64| {
            // About one event per percent.
            if done == total || done - last >= total / 100 {
                last = done;
                let _ = app.emit("runtime-progress", Progress { backend, done, total });
            }
        };
        let exe = update::install(backend, file.as_deref(), &mut progress, &mut |_| Ok(()))?;
        Ok::<_, sixlauncher_core::Error>(Installed { exe: Some(exe.display().to_string()) })
    })
    .await
    .map_err(err)?
    .map_err(err)
}

/// Only one look at a time, so two looks never announce the same news twice.
#[derive(Default)]
struct Notifier(tauri::async_runtime::Mutex<()>);

/// What changed since the last look (a new backend build, a new SixLauncher), always on: the
/// player has no switch for them. The window words each event in the player's language and
/// shows it as a desktop notification.
#[tauri::command]
async fn notifications_poll(app: AppHandle, notifier: State<'_, Notifier>) -> Result<Vec<notify::Event>, String> {
    let _one = notifier.0.lock().await;
    let current = app.package_info().version.to_string();
    let settings = config::NotificationsSection::default();
    tauri::async_runtime::spawn_blocking(move || notify::poll(&settings, &current)).await.map_err(err)
}

/// The package Tauri's bundler stamped into this binary, if any.
fn packaged() -> Option<&'static str> {
    use tauri::utils::config::BundleType;
    match tauri::utils::platform::bundle_type()? {
        BundleType::AppImage => Some("appimage"),
        BundleType::Deb => Some("deb"),
        BundleType::Rpm => Some("rpm"),
        BundleType::Nsis => Some("nsis"),
        _ => None,
    }
}

/// The updater's public key (tauri.conf.json > plugins.updater.pubkey, filled in by CI).
/// Without one nothing can be verified, so nothing is installed automatically.
fn updater_pubkey(app: &AppHandle) -> bool {
    pubkey(app).is_some()
}

fn pubkey(app: &AppHandle) -> Option<String> {
    app.config()
        .plugins
        .0
        .get("updater")
        .and_then(|u| u.get("pubkey"))
        .and_then(|k| k.as_str())
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(str::to_owned)
}

/// Whether a newer SixLauncher is published (the newest release's latest.json), and whether
/// this copy can install it by itself: an AppImage, the .deb / .rpm installed under /usr, the
/// Windows installer's copy or the Flatpak, from a signed release. The tarball and the .zip are
/// told where to download it.
#[tauri::command]
async fn app_update_check(app: AppHandle) -> Result<Option<selfupdate::Check>, String> {
    let current = app.package_info().version.to_string();
    let can_verify = updater_pubkey(&app);
    tauri::async_runtime::spawn_blocking(move || {
        let install = selfupdate::detect_current(packaged());
        selfupdate::fetch_manifest()
            .map(|m| m.map(|m| selfupdate::evaluate(&m, &current, install, can_verify)))
            .map_err(err)
    })
    .await
    .map_err(err)?
}

#[derive(Clone, Serialize)]
struct AppUpdateProgress {
    done: u64,
    total: Option<u64>,
}

/// Downloads the newest SixLauncher, checks its signature and installs it over this one
/// (the AppImage file is replaced; a .deb or .rpm is installed with pkexec, which asks for
/// the password). Progress arrives as `app-update-progress` events. Returns the version
/// installed, or None when there was nothing newer. The new version runs on the next start
/// (`app_restart`).
#[tauri::command]
async fn app_update_install(app: AppHandle) -> Result<Option<String>, String> {
    let Some(key) = pubkey(&app) else {
        return Err("this copy of SixLauncher has no updater public key".into());
    };
    // Tauri's updater cannot replace a Flatpak: the core downloads the signed bundle, checks it
    // with the same key and installs it on the host with `flatpak install`.
    if selfupdate::detect_current(packaged()) == selfupdate::Install::Flatpak {
        let current = app.package_info().version.to_string();
        let emitter = app.clone();
        return tauri::async_runtime::spawn_blocking(move || {
            let mut last = 0u64;
            selfupdate::install_flatpak(&current, &key, &mut |done, total| {
                let step = total.map_or(1 << 20, |t| (t / 100).max(1));
                if done - last >= step || Some(done) == total {
                    last = done;
                    let _ = emitter.emit("app-update-progress", AppUpdateProgress { done, total });
                }
            })
        })
        .await
        .map_err(err)?
        .map_err(err);
    }
    let Some(update) = app.updater().map_err(err)?.check().await.map_err(err)? else {
        return Ok(None);
    };
    let mut done = 0u64;
    let mut last = 0u64;
    let emitter = app.clone();
    update
        .download_and_install(
            move |chunk, total| {
                done += chunk as u64;
                // About one event per percent.
                let step = total.map_or(1 << 20, |t| (t / 100).max(1));
                if done - last >= step || Some(done) == total {
                    last = done;
                    let _ = emitter.emit("app-update-progress", AppUpdateProgress { done, total });
                }
            },
            || {},
        )
        .await
        .map_err(err)?;
    Ok(Some(update.version))
}

/// Starts the installed (new) SixLauncher in place of this one. Refused while the game runs,
/// since the window owns its process and its log.
#[tauri::command]
fn app_restart(app: AppHandle, running: State<Running>) -> Result<(), String> {
    if running.child.lock().unwrap().is_some() {
        return Err("stop the game before restarting SixLauncher".into());
    }
    // A Flatpak restarted from inside keeps running the old copy's files: the new one is
    // started on the host and this one closes.
    if selfupdate::detect_current(packaged()) == selfupdate::Install::Flatpak {
        selfupdate::flatpak_relaunch().map_err(err)?;
        app.exit(0);
        return Ok(());
    }
    app.request_restart();
    Ok(())
}

#[derive(Serialize)]
struct Hardware {
    gpus: Vec<gpu::Gpu>,
    /// The PCI address `auto` picks.
    auto: Option<String>,
    tools: perf::Tools,
}

/// The GPUs, and whether MangoHud and GameMode are installed where the game runs.
#[tauri::command]
async fn hardware() -> Result<Hardware, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let gpus = gpu::list();
        let auto = gpu::pick_auto(&gpus).map(|g| g.slot.clone());
        Hardware { gpus, auto, tools: perf::detect() }
    })
    .await
    .map_err(err)
}

#[tauri::command]
fn dry_run(config: Config) -> Result<String, String> {
    launch::build(&config).map(|l| l.shell_text()).map_err(err)
}

#[tauri::command]
fn create_desktop_entry(config: Config) -> Result<String, String> {
    let exec = sixlauncher_core::host::self_exec("sixlauncher-app");
    launch::write_desktop_entry(&config, &exec).map(|p| p.display().to_string()).map_err(err)
}

/// Starts the game. Its output arrives as `game-log` events and is also written
/// to the log file; `game-exit` carries the exit code.
#[tauri::command]
fn launch_game(app: AppHandle, running: State<Running>, config: Config, force: bool) -> Result<(), String> {
    if running.child.lock().unwrap().is_some() {
        return Err("the game is already running".into());
    }
    if !force {
        let fails = launch::blocking_failures(&config);
        if !fails.is_empty() {
            let list: Vec<String> = fails.iter().map(|c| format!("{}: {}", c.name, c.detail)).collect();
            return Err(list.join("\n"));
        }
    }
    let l = launch::build(&config).map_err(err)?;
    let runner = if config.backend.kind
    == config::BackendKind::Custom
{
    None
} else {
    Some(Runner::from_config(&config).map_err(err)?)
};
    start(app, &running, l, runner, Arc::new(|_: &AppHandle, _: &str| {}), Box::new(move |app: &AppHandle, code: Option<i32>| {
        let _ = app.emit("game-exit", code);
    }))
}

/// What `prep-exit` carries: the exit code, and whether `victory preload` finished and the
/// installed build is now marked prepared.
#[derive(Clone, Serialize)]
struct PrepExit {
    code: Option<i32>,
    prepared: bool,
}

/// Whether Jogar prepares the shaders before the game (launch::prepare_before_play).
#[tauri::command]
fn prepare_before_play(config: Config) -> bool {
    launch::prepare_before_play(&config)
}

/// VIctory: `victory preload`, in the game's place (Parar stops it). Its lines arrive as
/// `game-log`, its progress as `prep-line` (prep::PrepLine), and `prep-exit` says how it ended.

#[tauri::command]
fn prepare_shaders(app: AppHandle, running: State<Running>, config: Config) -> Result<(), String> {
    if running.child.lock().unwrap().is_some() {
        return Err("the game is already running".into());
    }
    let l = launch::prepare_shaders(&config).map_err(err)?;
    let runner = Some(
    Runner::from_config(&config).map_err(err)?
);
    start(
        app,
        &running,
        l,
        runner,
        Arc::new(move |app: &AppHandle, line: &str| {
            if let Some(event) = prep::parse(line) {
                let _ = app.emit("prep-line", event);
            }
        }),
        Box::new(move |app: &AppHandle, code: Option<i32>| {
            // `preload` says nothing at its end: its exit code does.
            let prepared = code == Some(0) && prep::mark_prepared(&config).is_ok();
            let _ = app.emit("prep-exit", PrepExit { code, prepared });
        }),
    )
}

type OnLine = Arc<dyn Fn(&AppHandle, &str) + Send + Sync>;
type OnExit = Box<dyn FnOnce(&AppHandle, Option<i32>) + Send>;

/// Runs `l` as the window's one process: its output goes to the log file and to `game-log`
/// (and to `on_line`); `on_exit` gets the exit code once every line was read. With PROTON_LOG=1
/// the output goes to Proton's log instead, which is followed while it runs.
fn start(
    app: AppHandle,
    running: &Running,
    l: launch::Launch,
    runner: Option<Runner>,
    on_line: OnLine,
    on_exit: OnExit,
) -> Result<(), String> {
    let _lifecycle = running.lifecycle.try_lock()
    .map_err(|_| {
        "Another launch or shutdown is in progress"
            .to_string()
    })?;

if running.child.lock().unwrap().is_some() {
    return Err(
        "The previous application is still active or cleaning up"
            .into()
    );
}
    let mut cmd = l.command().map_err(err)?;
    #[cfg(target_os = "linux")]
if runner.is_none() {
    use std::os::unix::process::CommandExt;

    cmd.process_group(0);
}
    let follow = launch::ProtonLog::start(&l.env);
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("{}: {e}", l.argv[0]))?;

    let log_path = launch::log_file();
    let _ = std::fs::create_dir_all(log_path.parent().unwrap());
    let log = Arc::new(Mutex::new(std::fs::File::create(&log_path).map_err(err)?));
    writeln!(log.lock().unwrap(), "# {}", l.argv.iter().map(|a| launch::shell_quote(a)).collect::<Vec<_>>().join(" ")).ok();
    if let Some(guard) = &l.guard {
        writeln!(log.lock().unwrap(), "{}", guard.describe()).ok();
    }
    let guard = l.guard.clone();

    let emit = {
        let (app, log) = (app.clone(), log.clone());
        let gate = Arc::new(Mutex::new(UiGate::default()));
        Arc::new(move |stream: &'static str, line: String| {
            writeln!(log.lock().unwrap(), "{line}").ok();
            on_line(&app, &line);
            // The window gets a share of the lines (the file gets them all): a backend can write
            // tens of long lines a second, and every one sent to the window cost WebKit memory it
            // kept, 2.9 GB in a 7-minute run on a 16 GB PC (2026-11-29).
            let (pass, dropped) = gate.lock().unwrap().admit(&line, std::time::Instant::now());
            if dropped > 0 {
                let note = format!("— {dropped} linhas do registro omitidas aqui (estão no arquivo {}) —", launch::log_file().display());
                let _ = app.emit("game-log", LogLine { stream: "stdout", line: note });
            }
            if pass {
                let line = if line.len() > UI_LINE_MAX { format!("{}…", &line[..line.floor_char_boundary(UI_LINE_MAX)]) } else { line };
                let _ = app.emit("game-log", LogLine { stream, line });
            }
        })
    };
    let mut readers = Vec::new();
    let pipes: [(&'static str, Option<Box<dyn std::io::Read + Send>>); 2] = [
        ("stdout", child.stdout.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>)),
        ("stderr", child.stderr.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>)),
    ];
    for (stream, pipe) in pipes {
        let Some(pipe) = pipe else { continue };
        let emit = emit.clone();
        readers.push(std::thread::spawn(move || {
            // Read to the end whatever comes: a line that is not UTF-8 must not stop the reading
            // (the pipe would fill and the program stall).
            let (mut pipe, mut buf, mut rest) = (pipe, [0u8; 8192], Vec::new());
            while let Ok(n @ 1..) = pipe.read(&mut buf) {
                for line in launch::split_lines(&mut rest, &buf[..n]) {
                    emit(stream, line);
                }
            }
            if !rest.is_empty() {
                emit(stream, String::from_utf8_lossy(&rest).into_owned());
            }
        }));
    }
    let ended = Arc::new(std::sync::atomic::AtomicBool::new(false));
    if let Some(mut follow) = follow {
        let (emit, ended) = (emit.clone(), ended.clone());
        readers.push(std::thread::spawn(move || {
            loop {
                let last = ended.load(std::sync::atomic::Ordering::SeqCst);
                for line in follow.poll() {
                    emit("stdout", line);
                }
                if last {
                    break;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }));
    }

    // The game's memory (memguard's scope), every second while it runs, in the log when it
    // moved; the peaks at the end. Shows how the memory grew if the game is ended for using too
    // much. Every second: from a game that runs to a desktop that stands still took seconds.
    if let Some(g) = guard.clone() {
        let (emit, ended) = (emit.clone(), ended.clone());
        readers.push(std::thread::spawn(move || {
            let mut dir = None;
            let (mut last, mut seen) = (None, None);
            // Below the ceilings: a game that only swaps (the machine standing still) is ended.
            let (mut watch, mut killed) = (sixlauncher_core::memguard::Watch::default(), false);
            while !ended.load(std::sync::atomic::Ordering::SeqCst) {
                if dir.is_none() {
                    dir = g.cgroup();
                }
                if let Some(d) = &dir {
                    let now = sixlauncher_core::memguard::usage(d);
                    if now.memory > 0 {
                        seen = Some(now);
                        if sixlauncher_core::memguard::worth_logging(last, now) {
                            emit("stdout", now.line(&g));
                            last = Some(now);
                        }
                    }
                    if !killed && let Some(why) = watch.check(&sixlauncher_core::memguard::strain(d)) {
                        emit(
                            "stderr",
                            format!("# the game was ended because {why}: the computer would have frozen ({})", now.line(&g).trim_start_matches("# ")),
                        );
                        g.kill();
                        killed = true;
                    }
                }
                for _ in 0..4 {
                    if ended.load(std::sync::atomic::Ordering::SeqCst) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
            // The peaks once more, if the scope is still there (it stays when it failed).
            let end = dir.as_deref().map(sixlauncher_core::memguard::usage).unwrap_or_default();
            if let Some(mut u) = seen {
                u.memory_peak = u.memory_peak.max(end.memory_peak);
                u.swap_peak = u.swap_peak.max(end.swap_peak);
                emit("stdout", u.line(&g));
            }
        }));
    }
    *running.child.lock().unwrap() = Some(child);
    *running.runner.lock().unwrap() = runner;
    let slot = running.child.clone();
let lifecycle = running.lifecycle.clone();

std::thread::spawn(move || {
        let code = loop {
            {
                let mut guard = slot.lock().unwrap();
                match guard.as_mut().map(|c| c.try_wait()) {
    Some(Ok(Some(status))) => {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;

            if let Some(signal) = status.signal() {
                emit(
                    "stdout",
                    format!(
                        "# Application terminated by signal {signal}"
                    ),
                );
            }
        }

        break status.code();
    }

    Some(Ok(None)) => {}

    Some(Err(_)) | None => {
        break None;
    }
}
            }
            std::thread::sleep(Duration::from_millis(250));
        };
        ended.store(true, std::sync::atomic::Ordering::SeqCst);
        for r in readers {
            let _ = r.join();
        }
        // Ended by its memory ceiling (memguard): said in the log, where the player looks.
        if let Some(guard) = guard.filter(|g| g.outcome()) {
            emit(
                "stderr",
                format!(
                    "# the game used all the memory it may use ({} of memory, {} of swap) and was ended so that the rest of the system keeps running",
                    sixlauncher_core::memguard::gib(guard.memory_max),
                    sixlauncher_core::memguard::gib(guard.swap_max)
                ),
            );
        }
        let _lifecycle = lifecycle.lock().unwrap();

*slot.lock().unwrap() = None;

on_exit(&app, code);
    });
    Ok(())
}
#[cfg(target_os = "linux")]
fn signal_custom_group(
    pid: u32,
    signal: &str,
) -> Result<bool, String> {
    let status = std::process::Command::new("/usr/bin/kill")
        .arg(signal)
        .arg("--")
        .arg(format!("-{pid}"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(err)?;

    Ok(status.success())
}

#[cfg(target_os = "linux")]
fn custom_group_alive(pid: u32) -> Result<bool, String> {
    signal_custom_group(pid, "-0")
}
#[tauri::command]
async fn stop_game(
    app: AppHandle,
    running: State<'_, Running>,
) -> Result<(), String> {
    let child_slot = running.child.clone();
    let runner_slot = running.runner.clone();
    let lifecycle = running.lifecycle.clone();

    tauri::async_runtime::spawn_blocking(move || {
        let _lifecycle = lifecycle.try_lock()
            .map_err(|_| {
                "Another launch or shutdown is in progress"
                    .to_string()
            })?;

        let pid = child_slot.lock().unwrap()
            .as_ref()
            .map(Child::id);

        #[cfg(target_os = "linux")]
        {
            let is_custom =
                runner_slot.lock().unwrap().is_none();

            if is_custom {
                let Some(pid) = pid else {
                    return Ok(());
                };

                if !custom_group_alive(pid)? {
                    return Ok(());
                }

                let _ = app.emit(
                    "game-log",
                    LogLine {
                        stream: "stdout",
                        line: "# Requesting graceful shutdown..."
                            .into(),
                    },
                );

                if !signal_custom_group(pid, "-TERM")? {
                    if custom_group_alive(pid)? {
                        return Err(
                            "Could not signal custom process group"
                                .into()
                        );
                    }

                    return Ok(());
                }

                // Allow five seconds for graceful cleanup.
                for _ in 0..20 {
                    std::thread::sleep(
                        Duration::from_millis(250)
                    );

                    if !custom_group_alive(pid)? {
                        return Ok(());
                    }
                }

                let _ = app.emit(
                    "game-log",
                    LogLine {
                        stream: "stdout",
                        line: "# Grace period expired. Forcing termination..."
                            .into(),
                    },
                );

                if !signal_custom_group(pid, "-KILL")?
                    && custom_group_alive(pid)?
                {
                    return Err(
                        "Could not terminate custom process group"
                            .into()
                    );
                }

                return Ok(());
            }
        }

        // Preserve the original runner cleanup.
        if let Some(runner) =
            runner_slot.lock().unwrap().as_ref()
            && let Some(mut kill) = runner.kill_command(pid)
        {
            let _ = kill.status();
        }

        if let Some(child) =
            child_slot.lock().unwrap().as_mut()
        {
            let _ = child.kill();
        }

        Ok(())
    })
    .await
    .map_err(err)?
}

fn main() {
    sixlauncher_core::paths::migrate_legacy_dirs();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_notification::init())
        .manage(Running::default())
        .manage(Notifier::default())
        .invoke_handler(tauri::generate_handler![
            prepare_before_play,
            get_state,
            save_config,
            guess_backend,
            victory_menu,
            victory_menu_set,
            gfx_tune,
            gfx_tune_apply,
            run_doctor,
            apply_fixes,
            report_default_path,
            export_report,
            game_info,
            find_games,
            verify_game,
            verify_file,
            setup_prefix,
            dry_run,
            hardware,
            runtime_status,
            runtime_rollback,
            install_runtime,
            list_protons,
            proton_available,
            proton_install,
            proton_remove,
            app_update_check,
            app_update_install,
            app_restart,
            notifications_poll,
            create_desktop_entry,
            launch_game,
            prepare_shaders,
            stop_game
        ])
        .run(tauri::generate_context!())
        .expect("error while running SixLauncher");
}
