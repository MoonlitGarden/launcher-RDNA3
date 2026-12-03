//! Turning a configuration into a running process.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Serialize;

use crate::config::Config;
use crate::doctor::{self, Check, Status};
use crate::runners::Runner;
use crate::{backends, gamedir, gpu, paths, perf};
use crate::{Error, Result};

/// The command line, the environment additions and the working folder of a run.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Launch {
    pub argv: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub cwd: PathBuf,
    pub cache: PathBuf,
    /// The runner's prefix folder (Proton's STEAM_COMPAT_DATA_PATH, Wine's WINEPREFIX), created
    /// by the run: Proton opens `pfx.lock` in it first and does not create it (Steam always
    /// does). None when the program runs natively (Windows), which has no prefix.
    pub prefix: Option<PathBuf>,
    /// The memory ceiling it runs under (memguard), if this system offers one.
    pub guard: Option<crate::memguard::Guard>,
    /// Proton's install folder when the run goes straight into its prefix (`runinprefix`):
    /// the prefix's copies of vkd3d-proton are brought level with it first ([`refresh_vkd3d`]).
    pub proton: Option<PathBuf>,
    /// VIctory-NVIDIA's `nvidia-sdk` folder and the cache to download into, when the F1 menu's
    /// settings want DLSS: NVIDIA's files are put there first ([`crate::streamline`]).
    pub streamline: Option<(PathBuf, PathBuf)>,
}
/// Build a launch command for an externally managed script.
pub fn build_custom(cfg: &Config) -> Result<Launch> {
    let plan = backends::custom_plan(cfg)?;

    let cwd = cfg.custom_working_dir().ok_or_else(|| {
        Error::Config("no custom working directory is set".into())
    })?;

    if !cwd.is_absolute() || !cwd.is_dir() {
        return Err(Error::Config(
            format!("invalid working directory: {}", cwd.display())
        ));
    }

    if !plan.exe.is_absolute() || !plan.exe.is_file() {
        return Err(Error::Config(
            format!("invalid launch script: {}", plan.exe.display())
        ));
    }

    let mut argv = vec![plan.exe.to_string_lossy().into_owned()];
    argv.extend(plan.args);

    Ok(Launch {
        argv,
        env: plan.env,
        cwd,
        cache: cfg.cache_dir(),
        prefix: None,
        guard: None,
        proton: None,
        streamline: None,
    })
}
pub fn build(cfg: &Config) -> Result<Launch> {
    let tools = if perf::wanted(cfg) { perf::detect() } else { perf::Tools::default() };
    build_with(cfg, &gpu::list(), &tools)
}

/// [`build`] on a machine with these GPUs and these tools installed.
pub fn build_with(cfg: &Config, gpus: &[gpu::Gpu], tools: &perf::Tools) -> Result<Launch> {
        if cfg.backend.kind == crate::config::BackendKind::Custom {
        return build_custom(cfg);
    }
    let game_dir = cfg.game_dir().ok_or_else(|| Error::Game("no game folder is set".into()))?;
    let info = gamedir::inspect(&game_dir)?;
    let game_exe = gamedir::resolve_exe(&info)?;
    let plan = backends::plan(cfg, &game_exe)?;
    // VIctory is a console program: through Proton's steam.exe it gets a Wine console window of
    // its own and the Log tab stays empty. In the prefix directly its output (`play`'s log, the
    // F1 menu's file, DLSS) comes to the launcher.
    use crate::config::BackendKind;
    let console = cfg.backend.kind == BackendKind::Victory;
    let mut launch = wrap_as(cfg, plan, gpus, console)?;
    if cfg.backend.kind == BackendKind::Victory {
        victory_pipeline_cache(&mut launch, cfg);
    }
    if cfg.backend.kind == BackendKind::Victory && launch.prefix.is_some() && !cfg!(test) && crate::streamline::wanted(cfg) {
        launch.streamline = Some((crate::streamline::home(cfg), cfg.cache_dir()));
    }
    launch.env.extend(perf::env_for(&cfg.performance));
    launch.env.extend(cfg.env.clone());
    // Memory: a light Proton log, never over a value the user or the process environment set.
    let seen: BTreeMap<String, String> = std::env::vars().chain(launch.env.clone()).collect();
    launch.env.extend(crate::memguard::run_env(&seen));
    let mut argv = perf::wrapper(&cfg.performance, tools);
    argv.append(&mut launch.argv);
    launch.argv = argv;
    Ok(launch)
}

/// A backend's plan run through the configured runner, on the chosen GPU.
/// `console`: the program is a console tool whose output the launcher reads
/// ([`Runner::argv_console`]).
fn wrap_as(cfg: &Config, plan: backends::Plan, gpus: &[gpu::Gpu], console: bool) -> Result<Launch> {
    let runner = Runner::from_config(cfg)?;
    let prefix = match &runner {
        Runner::Proton(p) => Some(p.compat_dir.clone()),
        Runner::Wine(w) => Some(w.prefix.clone()),
        Runner::Native => None,
    };
    let base: BTreeMap<String, String> = std::env::vars().collect();
    let mut env = runner.env(&base);
    env.extend(plan.env);
    env.extend(gpu::env_for(cfg, gpus));
    let argv = if console { runner.argv_console(&plan.exe, &plan.args) } else { runner.argv(&plan.exe, &plan.args) };
    // `runinprefix` runs Wine as is: the D3D12 and DXGI overrides Proton's `run` verbs set are
    // ours to set, or the program gets Wine's d3d12 and no D3D12 device (a white, frozen window).
    let in_prefix = argv.get(1).is_some_and(|verb| verb == "runinprefix");
    let proton = match &runner {
        Runner::Proton(p) if in_prefix => Some(p.proton_dir.clone()),
        _ => None,
    };
    if matches!(runner, Runner::Proton(_)) && in_prefix {
        let existing = env.get("WINEDLLOVERRIDES").or(base.get("WINEDLLOVERRIDES")).cloned();
        let mut overrides = crate::runners::merge_dll_overrides(existing.as_deref(), crate::runners::PROTON_PREFIX_OVERRIDE);
        // DXVK-NVAPI (DLSS, Reflex): Proton's `run` verbs make it native when
        // PROTON_ENABLE_NVAPI=1; `runinprefix` leaves Wine's stub, and VIctory's DLSS found no
        // NVIDIA driver behind it.
        if env.get("PROTON_ENABLE_NVAPI").or(base.get("PROTON_ENABLE_NVAPI")).is_some_and(|v| v == "1") {
            overrides.push_str(";nvapi64,nvofapi64=n");
        }
        env.insert("WINEDLLOVERRIDES".into(), overrides);
    }
    Ok(Launch { argv, env, cwd: cfg.data_dir(), cache: cfg.cache_dir(), prefix, guard: crate::memguard::plan(), proton, streamline: None })
}

/// Whether VIctory's shaders can be prepared ahead of a run: both SixLauncher forks have
/// `preload` (VIctory-NVIDIA's and VIctory-AMD's builds).
pub fn can_prepare(cfg: &Config) -> bool {
    cfg.backend.kind == crate::config::BackendKind::Victory && cfg.backend_exe().is_some_and(|e| e.is_file())
}

/// Whether Jogar first prepares the shaders: a build that can, nothing that stops a run (the
/// refusal comes first), and no preparation finished for the installed build.
pub fn prepare_before_play(cfg: &Config) -> bool {
    can_prepare(cfg) && blocking_failures(cfg).is_empty() && !crate::prep::prepared(cfg)
}

/// VIctory's shader preparation (`victory preload`), through the same runner and GPU as a run but
/// without MangoHud or GameMode: there is no game window.
pub fn prepare_shaders(cfg: &Config) -> Result<Launch> {
    if !can_prepare(cfg) {
        return Err(Error::Config("this VIctory build does not prepare its shaders ahead of a run".into()));
    }
    let mut launch = wrap_as(cfg, backends::victory_prepare_plan(cfg)?, &gpu::list(), true)?;
    victory_pipeline_cache(&mut launch, cfg);
    launch.env.extend(cfg.env.clone());
    Ok(launch)
}

/// vkd3d-proton's own shader cache off for VIctory (`VKD3D_SHADER_CACHE_PATH=0`), unless the
/// player sets it. With it on (Proton's default), a D3D12 pipeline library holds only references
/// into that cache: VIctory's library came out 516 KB for 1,588 pipelines (on Windows it holds
/// the driver's code, over a gigabyte), vkd3d's cache 120 KB, and in the game each of the 1,606
/// pipelines started early took 2 to 50 s to load, compiled again, after a whole preparation
/// (2026-11-30). Off, the library holds the compiled pipelines themselves.
pub const VICTORY_VKD3D_CACHE: (&str, &str) = ("VKD3D_SHADER_CACHE_PATH", "0");

fn victory_pipeline_cache(launch: &mut Launch, cfg: &Config) {
    let (k, v) = VICTORY_VKD3D_CACHE;
    if launch.prefix.is_some() && !cfg.env.contains_key(k) {
        launch.env.insert(k.to_owned(), v.to_owned());
    }
}

/// Brings the vkd3d-proton DLLs in Proton's prefix `compat`/pfx level with those of the Proton
/// in `proton`, and says what it changed. Proton copies them into the prefix only when its
/// prefix version changes, and only through its `run` verbs: VIctory runs through
/// `runinprefix`, which copies nothing, and a newer build of the same Proton (its
/// bleeding-edge branch, same prefix version 11.0-100) left the prefix on the old d3d12core,
/// whose shader compiler recursed forever on seven of the title's compute programs
/// (2026-11-29). Proton's own copies are files (or links) of the same name, overwritten here.
pub fn refresh_vkd3d(proton: &Path, compat: &Path) -> Vec<String> {
    let mut said = Vec::new();
    let windows = compat.join("pfx/drive_c/windows");
    for (arch, dest) in [("x86_64-windows", "system32"), ("i386-windows", "syswow64")] {
        let from = proton.join("files/lib/wine/vkd3d-proton").join(arch);
        for dll in ["d3d12.dll", "d3d12core.dll"] {
            let (src, dst) = (from.join(dll), windows.join(dest).join(dll));
            let Ok(new) = fs::read(&src) else { continue };
            if !dst.parent().is_some_and(Path::is_dir) || fs::read(&dst).is_ok_and(|old| old == new) {
                continue;
            }
            // A link of Proton's to its own file: replaced, not written through.
            let _ = fs::remove_file(&dst);
            match fs::write(&dst, &new) {
                Ok(()) => said.push(format!("the prefix's {dest}/{dll} brought level with Proton's ({})", src.display())),
                Err(e) => said.push(format!("could not update the prefix's {dest}/{dll}: {e}")),
            }
        }
    }
    said
}

/// The configuration checks that stop a run.
pub fn blocking_failures(cfg: &Config) -> Vec<Check> {
    doctor::config_checks(cfg).into_iter().filter(|c| c.status == Status::Fail).collect()
}

impl Launch {
    /// The command, with its data, cache and prefix folders created, and Proton's log folder
    /// (PROTON_LOG_DIR), which Proton writes steam-*.log into without creating it.
    pub fn command(&self) -> Result<Command> {
        fs::create_dir_all(&self.cwd)?;
        fs::create_dir_all(&self.cache)?;
        if let Some(prefix) = &self.prefix {
            fs::create_dir_all(prefix)?;
            if let Some(logs) = self.env.get("PROTON_LOG_DIR").filter(|d| !d.is_empty()) {
                fs::create_dir_all(logs)?;
            }
            if let Some(proton) = &self.proton {
                for line in refresh_vkd3d(proton, prefix) {
                    eprintln!("# {line}");
                }
            }
            if let Some((home, cache)) = &self.streamline {
                match crate::streamline::ensure(home, cache) {
                    Ok(lines) => lines.iter().for_each(|l| eprintln!("# {l}")),
                    Err(e) => eprintln!("# VIctory-NVIDIA: NVIDIA's DLSS files could not be fetched ({e}); this run goes without DLSS"),
                }
            }
        }
        let mut argv: Vec<std::ffi::OsString> = self.argv.iter().map(Into::into).collect();
        if let Some(guard) = &self.guard {
            argv = guard.wrap(&argv);
        }
        Ok(crate::host::command(&argv, &self.env, Some(&self.cwd)))
    }

    /// The launch as shell lines: the environment, the folder, the command.
    pub fn shell_text(&self) -> String {
        let mut out = String::new();
        for (k, v) in &self.env {
            out += &format!("{k}={}\n", shell_quote(v));
        }
        out += &format!("cd {}\n", shell_quote(&self.cwd.to_string_lossy()));
        out += &self.argv.iter().map(|a| shell_quote(a)).collect::<Vec<_>>().join(" ");
        out.push('\n');
        out
    }
}

pub fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "@%+=:,./-_".contains(c)) {
        s.to_owned()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// With PROTON_LOG=1 Proton sends the program's own output (stdout and stderr) to
/// steam-<SteamAppId>.log instead of the run's output: that file, or None when it is off.
pub fn proton_log_path(env: &BTreeMap<String, String>) -> Option<PathBuf> {
    let dir = env.get("PROTON_LOG_DIR").filter(|d| !d.is_empty())?;
    env.get("PROTON_LOG").filter(|on| !on.is_empty() && *on != "0")?;
    let id = env.get("SteamAppId").map_or("0", String::as_str);
    Some(Path::new(dir).join(format!("steam-{id}.log")))
}

/// A line of Proton's log that is Wine's or Proton's own, not the program's: `0024:...` thread
/// traces, `12.345:...` timestamps, the header, blank lines.
pub fn proton_noise(l: &str) -> bool {
    let head: String = l.chars().take_while(|c| *c != ':').collect();
    let traced = !head.is_empty() && head.len() <= 12 && head.chars().all(|c| c.is_ascii_hexdigit() || c == '.');
    traced
        || l.starts_with("======")
        || l.starts_with("Proton:")
        || l.starts_with("Options:")
        || l.starts_with("SteamGameId:")
        || l.starts_with("Command:")
        || l.starts_with("System WINE")
        || l.starts_with("pid ")
        || l.trim().is_empty()
}

/// After a run that failed: the last `max` of the program's own lines in Proton's log.
pub fn proton_log_tail(env: &BTreeMap<String, String>, max: usize) -> Vec<String> {
    let Some(Ok(bytes)) = proton_log_path(env).map(fs::read) else { return Vec::new() };
    let start = bytes.len().saturating_sub(1 << 20);
    let text = String::from_utf8_lossy(&bytes[start..]);
    let mine: Vec<String> = text.lines().filter(|l| !proton_noise(l)).map(str::to_owned).collect();
    mine[mine.len().saturating_sub(max)..].to_vec()
}

/// Splits `more` onto what is left in `rest` into whole lines (lossy UTF-8, without the line
/// end); a last line with no end stays in `rest` for the next call.
pub fn split_lines(rest: &mut Vec<u8>, more: &[u8]) -> Vec<String> {
    rest.extend_from_slice(more);
    let Some(last) = rest.iter().rposition(|&b| b == b'\n') else { return Vec::new() };
    let whole: Vec<u8> = rest.drain(..last).collect();
    rest.remove(0); // the last line end
    whole.split(|&b| b == b'\n').map(|l| String::from_utf8_lossy(l.strip_suffix(b"\r").unwrap_or(l)).into_owned()).collect()
}

/// Follows Proton's log while the program runs, so its output (the shader build's progress
/// included) reaches the window even with PROTON_LOG=1. Proton rewrites the file on each run;
/// a file that shrank is read again from the start.
pub struct ProtonLog {
    path: PathBuf,
    read: u64,
    rest: Vec<u8>,
}

impl ProtonLog {
    /// For a run with this environment, when Proton logs. The last run's file goes first: Proton
    /// overwrites it anyway, and none of it is mistaken for this run's.
    pub fn start(env: &BTreeMap<String, String>) -> Option<Self> {
        let path = proton_log_path(env)?;
        let _ = fs::remove_file(&path);
        Some(Self { path, read: 0, rest: Vec::new() })
    }

    /// The program's lines written since the last call.
    pub fn poll(&mut self) -> Vec<String> {
        use std::io::{Read, Seek, SeekFrom};
        let Ok(mut f) = fs::File::open(&self.path) else { return Vec::new() };
        let len = f.metadata().map_or(0, |m| m.len());
        if len < self.read {
            self.read = 0;
            self.rest.clear();
        }
        let mut more = Vec::new();
        if f.seek(SeekFrom::Start(self.read)).is_err() || f.read_to_end(&mut more).is_err() {
            return Vec::new();
        }
        self.read += more.len() as u64;
        split_lines(&mut self.rest, &more).into_iter().filter(|l| !proton_noise(l)).collect()
    }
}

/// Where a run started from the menu writes its output.
pub fn log_file() -> PathBuf {
    paths::state_dir().join("last-run.log")
}

/// An `Exec=` argument (desktop entry spec: double quotes, backslash escapes;
/// Exec is also a string value, whose own escaping doubles each backslash).
pub fn desktop_quote(arg: &str) -> String {
    if !arg.chars().any(|c| " \t\n\"'\\><~|&;$*?#()`".contains(c)) {
        return arg.to_owned();
    }
    let mut q = String::from("\"");
    for c in arg.chars() {
        if "\"`$\\".contains(c) {
            q.push('\\');
        }
        q.push(c);
    }
    q.push('"');
    q.replace('\\', "\\\\")
}

pub fn desktop_entry(cfg: &Config, exec: &[String]) -> String {
    let title = cfg
        .game_dir()
        .and_then(|d| gamedir::inspect(&d).ok())
        .map(|i| i.title())
        .unwrap_or_else(|| "SixLauncher".into());
    let backend = cfg.backend.kind.display();
    let exec: Vec<String> = exec.iter().map(|a| desktop_quote(a)).collect();
    format!(
        "[Desktop Entry]\nType=Application\nName={title} (SixLauncher)\nComment=Runs your copy through {backend} on Wine/Proton\n\
         Exec={}\nTerminal=false\nCategories=Game;\n",
        exec.join(" ")
    )
}

/// A command-line argument as Windows programs split them (CommandLineToArgvW's rules).
pub fn windows_quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.chars().any(|c| c == ' ' || c == '\t' || c == '"') {
        return arg.to_owned();
    }
    let mut q = String::from("\"");
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                q.push_str(&"\\".repeat(slashes * 2 + 1));
                slashes = 0;
            }
            _ => {
                q.push_str(&"\\".repeat(slashes));
                slashes = 0;
            }
        }
        if c != '\\' {
            q.push(c);
        }
    }
    q.push_str(&"\\".repeat(slashes * 2));
    q.push('"');
    q
}

/// The menu entry: a `.desktop` file in the applications folder, or on Windows a shortcut
/// (`.lnk`) in the Start menu, written by PowerShell through WScript.Shell.
pub fn write_desktop_entry(cfg: &Config, exec: &[String]) -> Result<PathBuf> {
    if cfg!(windows) {
        return write_start_menu_shortcut(cfg, exec);
    }
    let path = paths::applications_dir().join("sixlauncher.desktop");
    fs::create_dir_all(path.parent().unwrap_or(Path::new("/")))?;
    fs::write(&path, desktop_entry(cfg, exec))?;
    Ok(path)
}

fn write_start_menu_shortcut(cfg: &Config, exec: &[String]) -> Result<PathBuf> {
    let title = cfg
        .game_dir()
        .and_then(|d| gamedir::inspect(&d).ok())
        .map(|i| i.title())
        .unwrap_or_else(|| "SixLauncher".into());
    // Characters a file name cannot hold become spaces.
    let name: String = title.chars().map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { ' ' } else { c }).collect();
    let dir = paths::applications_dir();
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{} (SixLauncher).lnk", name.trim()));
    let (target, args) = exec.split_first().ok_or_else(|| Error::Config("nothing to start from the shortcut".into()))?;
    let args: Vec<String> = args.iter().map(|a| windows_quote(a)).collect();
    // The values travel as variables, so no quoting of PowerShell's own is needed.
    let script = "$s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:SL_LNK); \
                  $s.TargetPath = $env:SL_TARGET; $s.Arguments = $env:SL_ARGS; \
                  $s.WorkingDirectory = Split-Path -Parent $env:SL_TARGET; $s.Save()";
    let mut env: BTreeMap<String, String> = std::env::vars().collect();
    env.insert("SL_LNK".into(), path.to_string_lossy().into_owned());
    env.insert("SL_TARGET".into(), target.clone());
    env.insert("SL_ARGS".into(), args.join(" "));
    let argv: Vec<std::ffi::OsString> =
        ["powershell", "-NoProfile", "-NonInteractive", "-Command", script].iter().map(Into::into).collect();
    let out = crate::host::command(&argv, &env, None).output()?;
    if !out.status.success() || !path.is_file() {
        return Err(Error::Config(format!(
            "could not create the Start menu shortcut ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{BackendKind, RunnerKind};
    use crate::runners;
    use crate::testutil::{self, TempHome};

    fn victory_config(h: &TempHome) -> (Config, PathBuf, PathBuf, PathBuf) {
        let game = testutil::fake_game(h.path());
        let exe = testutil::fake_pe(&h.path().join("VIctory build/victory.exe"), 0x8664);
        let proton = testutil::fake_proton(&h.home().join(".local/share/Steam/compatibilitytools.d"), "GE-Proton10-1");
        let mut cfg = Config::default();
        cfg.game.dir = Some(game.clone());
        cfg.game.args = vec!["-windowed".into(), "a b".into()];
        cfg.backend.kind = BackendKind::Victory;
        cfg.backend.exe = Some(exe.clone());
        (cfg, game, exe, proton)
    }

    #[test]
    fn prefix_vkd3d_follows_protons() {
        let t = tempfile::tempdir().unwrap();
        let (proton, compat) = (t.path().join("proton"), t.path().join("compat"));
        let from = proton.join("files/lib/wine/vkd3d-proton/x86_64-windows");
        let sys = compat.join("pfx/drive_c/windows/system32");
        fs::create_dir_all(&from).unwrap();
        fs::create_dir_all(&sys).unwrap();
        fs::write(from.join("d3d12core.dll"), b"new").unwrap();
        fs::write(sys.join("d3d12core.dll"), b"old").unwrap();
        assert_eq!(refresh_vkd3d(&proton, &compat).len(), 1);
        assert_eq!(fs::read(sys.join("d3d12core.dll")).unwrap(), b"new");
        assert!(refresh_vkd3d(&proton, &compat).is_empty(), "level already");
        assert!(!compat.join("pfx/drive_c/windows/syswow64/d3d12core.dll").exists(), "no folder, nothing made");
    }

    #[test]
    fn proton_launch_creates_the_compat_folder() {
        // Proton opens compatdata/pfx.lock before anything else and does not create the
        // folder itself (Steam always does): a run without "Preparar prefixo" failed with
        // FileNotFoundError on pfx.lock.
        let h = TempHome::new();
        let (cfg, ..) = victory_config(&h);
        let compat = cfg.prefix();
        assert!(!compat.exists());
        build(&cfg).unwrap().command().unwrap();
        assert!(compat.is_dir(), "{} was not created", compat.display());
    }

    #[test]
    fn proton_launch_creates_the_log_folder() {
        // With "Logs detalhados", Proton writes steam-*.log into PROTON_LOG_DIR, which nothing
        // created: the log never appeared.
        let h = TempHome::new();
        let (mut cfg, ..) = victory_config(&h);
        cfg.env.insert("PROTON_LOG".into(), "1".into());
        let logs = crate::report::proton_log_dir();
        assert!(!logs.exists());
        build(&cfg).unwrap().command().unwrap();
        assert!(logs.is_dir(), "{} was not created", logs.display());
    }

    #[test]
    fn wine_launch_creates_the_prefix_folder() {
        let h = TempHome::new();
        let (mut cfg, ..) = victory_config(&h);
        let wine = testutil::executable(&h.path().join("bin/wine"), "#!/bin/sh\necho wine-9.22\n");
        let prefix = h.path().join("new prefix");
        cfg.runner.kind = RunnerKind::Wine;
        cfg.runner.path = Some(wine);
        cfg.runner.prefix = Some(prefix.clone());
        build(&cfg).unwrap().command().unwrap();
        assert!(prefix.is_dir(), "{} was not created", prefix.display());
    }

    #[test]
    fn proton_launch_gives_protonfixes_a_game_id() {
        // protonfixes reads SteamAppId / SteamGameId, else the last number of
        // STEAM_COMPAT_DATA_PATH; ".../compatdata" has none, so GE-Proton stopped with IndexError.
        let h = TempHome::new();
        let (cfg, ..) = victory_config(&h);
        let env = build(&cfg).unwrap().env;
        assert_eq!(env.get("SteamAppId").map(String::as_str), Some("0"));
        assert_eq!(env.get("SteamGameId").map(String::as_str), Some("0"));
        let mut base = BTreeMap::new();
        base.insert("SteamAppId".to_string(), "123".to_string());
        let kept = Runner::from_config(&cfg).unwrap().env(&base);
        assert!(!kept.contains_key("SteamAppId"), "an id already set is kept");
    }

    #[test]
    fn the_programs_own_lines_come_back_from_protons_log() {
        let t = tempfile::tempdir().unwrap();
        fs::write(
            t.path().join("steam-0.log"),
            "======================\nProton: 11.0\nSteamGameId: 0\nCommand: ['x']\nOptions: {}\n\
             0024:fixme:ntdll:x stub\n12.345:0024:err:module:y\nError: reading Z:\\g\\MicrosoftGame.config\n\
             Caused by: not found\npid 42 != 41, skipping destruction (fork without exec?)\n",
        )
        .unwrap();
        let mut env = BTreeMap::from([("PROTON_LOG_DIR".to_string(), t.path().display().to_string()), ("PROTON_LOG".to_string(), "1".to_string())]);
        assert_eq!(proton_log_tail(&env, 10), ["Error: reading Z:\\g\\MicrosoftGame.config", "Caused by: not found"]);
        assert_eq!(proton_log_tail(&env, 1), ["Caused by: not found"]);
        env.insert("PROTON_LOG".into(), "0".into());
        assert!(proton_log_tail(&env, 10).is_empty());
    }

    #[test]
    fn lines_are_split_across_reads_lossily() {
        let mut rest = Vec::new();
        assert!(split_lines(&mut rest, b"prepare st").is_empty());
        assert_eq!(split_lines(&mut rest, b"ep 1/2 shaders\r\nwarm-up \xff 3\nhalf"), ["prepare step 1/2 shaders", "warm-up \u{fffd} 3"]);
        assert_eq!(split_lines(&mut rest, b"\n\n"), ["half", ""]);
        assert!(rest.is_empty());
    }

    #[test]
    fn protons_log_is_followed_while_the_program_runs() {
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join("steam-0.log");
        fs::write(&file, "Error: the last run's\n").unwrap();
        let env = BTreeMap::from([("PROTON_LOG_DIR".to_string(), t.path().display().to_string()), ("PROTON_LOG".to_string(), "1".to_string())]);
        let mut log = ProtonLog::start(&env).unwrap();
        assert!(log.poll().is_empty(), "the last run's file is gone, and no file yet is no line");
        fs::write(&file, "Proton: 11.0\n0024:fixme:x\nprepare step 1/2 shaders\nwarm-up 50 sha").unwrap();
        assert_eq!(log.poll(), ["prepare step 1/2 shaders"]);
        let mut f = fs::OpenOptions::new().append(true).open(&file).unwrap();
        std::io::Write::write_all(&mut f, b"ders so far, 3 s\n").unwrap();
        assert_eq!(log.poll(), ["warm-up 50 shaders so far, 3 s"]);
        fs::write(&file, "prepare done 9\n").unwrap();
        assert_eq!(log.poll(), ["prepare done 9"], "a rewritten file is read from the start");
        assert!(ProtonLog::start(&BTreeMap::new()).is_none());
    }

    #[test]
    fn a_console_tool_runs_in_the_prefix_without_steam_exe() {
        let h = TempHome::new();
        let (cfg, ..) = victory_config(&h);
        let runner = Runner::from_config(&cfg).unwrap();
        let exe = Path::new("/rt/victory.exe");
        let args = ["preload".to_string()];
        assert_eq!(runner.argv_console(exe, &args)[1], "waitforexitandrun", "no prefix yet: Proton creates it");
        let pfx = cfg.prefix().join("pfx");
        fs::create_dir_all(&pfx).unwrap();
        fs::write(pfx.join("system.reg"), "").unwrap();
        assert_eq!(&runner.argv_console(exe, &args)[1..], ["runinprefix", "/rt/victory.exe", "preload"]);
        assert_eq!(runner.argv(exe, &args)[1], "waitforexitandrun", "the game still goes through steam.exe");
    }

    #[test]
    fn jogar_prepares_the_shaders_only_when_needed() {
        let h = TempHome::new();
        let (mut cfg, ..) = victory_config(&h);
        assert!(blocking_failures(&cfg).is_empty(), "{:?}", blocking_failures(&cfg));
        assert!(prepare_before_play(&cfg), "not prepared yet");
        crate::prep::mark_prepared(&cfg).unwrap();
        assert!(!prepare_before_play(&cfg), "prepared for this build");
        // A new build (another size): prepared again.
        let mut exe = fs::OpenOptions::new().append(true).open(cfg.backend.exe.as_ref().unwrap()).unwrap();
        std::io::Write::write_all(&mut exe, b"new build").unwrap();
        assert!(prepare_before_play(&cfg), "another build");
        cfg.game.dir = None;
        assert!(!prepare_before_play(&cfg), "a run that cannot start is refused first");
    }

    #[test]
    fn victory_runs_in_the_prefix_and_writes_to_the_log() {
        let h = TempHome::new();
        let (mut cfg, ..) = victory_config(&h);
        let pfx = cfg.prefix().join("pfx");
        fs::create_dir_all(&pfx).unwrap();
        fs::write(pfx.join("system.reg"), "").unwrap();
        cfg.game.args.clear();
        let victory = build_with(&cfg, &[], &perf::Tools::default()).unwrap();
        assert_eq!(victory.argv[1], "runinprefix", "VIctory's `play` writes to the log");
        assert!(victory.argv.iter().any(|a| a == "play"));
        assert!(victory.env["WINEDLLOVERRIDES"].starts_with("d3d12,d3d12core,dxgi=n,b"));
        assert_eq!(victory.env["VKD3D_SHADER_CACHE_PATH"], "0", "the pipeline library holds the pipelines");
        let prep = prepare_shaders(&cfg).unwrap();
        assert!(prep.argv.iter().any(|a| a == "preload"));
        assert_eq!(prep.env["VKD3D_SHADER_CACHE_PATH"], "0", "the same for the preparation");
        assert!(prep.env["WINEDLLOVERRIDES"].starts_with("d3d12,d3d12core,dxgi=n,b"));
    }

    #[test]
    fn proton_launch_runs_the_backend() {
        let h = TempHome::new();
        let (cfg, game, exe, proton) = victory_config(&h);
        assert!(blocking_failures(&cfg).is_empty(), "{:?}", blocking_failures(&cfg));
        let launch = build(&cfg).unwrap();
        let rec = h.path().join("rec");
        let status = launch.command().unwrap().env("SIXLAUNCHER_TEST_OUT", &rec).output().unwrap().status;
        assert_eq!(status.code(), Some(7)); // the fake proton's exit code comes back
        let argv: Vec<String> = fs::read_to_string(rec.with_extension("argv")).unwrap().lines().map(str::to_owned).collect();
        assert_eq!(
            argv,
            [
                "waitforexitandrun",
                &exe.to_string_lossy(),
                "run",
                &paths::to_windows(&game.join("bin/title.exe")),
                "--execute",
                "--unimplemented",
                "trap",
                "--",
                "-windowed",
                "a b"
            ]
        );
        assert_eq!(launch.argv[0], proton.join("proton").to_string_lossy());
        let env = fs::read_to_string(rec.with_extension("env")).unwrap();
        assert!(env.contains(&format!("STEAM_COMPAT_DATA_PATH={}", cfg.prefix().display())), "{env}");
        assert!(env.contains(&format!("VICTORY_GAME_DIR={}", paths::to_windows(&game))), "{env}");
        assert_eq!(fs::read_to_string(rec.with_extension("cwd")).unwrap().trim(), cfg.data_dir().to_string_lossy());
        assert!(cfg.cache_dir().is_dir());
    }

    #[test]
    fn missing_game_blocks_the_run() {
        let h = TempHome::new();
        let (mut cfg, ..) = victory_config(&h);
        cfg.game.dir = None;
        let names: Vec<String> = blocking_failures(&cfg).into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["game"]);
        assert!(build(&cfg).is_err());
    }

    #[test]
    fn wine_launch_sets_overrides() {
        let h = TempHome::new();
        let game = testutil::fake_game(h.path());
        let exe = testutil::fake_pe(&h.path().join("xcl/xcl.exe"), 0x8664);
        for dll in ["dxcompiler.dll", "dxil.dll"] {
            testutil::fake_pe(&exe.with_file_name(dll), 0x8664);
        }
        let prefix = testutil::fake_wine_prefix(&h.path().join("pfx"));
        let release = h.path().join("vkd3d");
        for dll in runners::VKD3D_DLLS {
            testutil::fake_pe(&release.join("x64").join(dll), 0x8664);
        }
        let wine = testutil::executable(&h.path().join("bin/wine"), "#!/bin/sh\necho wine-9.22\n");
        let mut cfg = Config::default();
        cfg.game.dir = Some(game.clone());
        cfg.backend.kind = BackendKind::Xcl;
        cfg.backend.exe = Some(exe.clone());
        cfg.runner.kind = RunnerKind::Wine;
        cfg.runner.path = Some(wine.clone());
        cfg.runner.prefix = Some(prefix.clone());
        cfg.runner.vkd3d_dir = Some(release);
        assert_eq!(blocking_failures(&cfg).len(), 1); // vkd3d-proton not installed yet
        Runner::from_config(&cfg).unwrap().setup(&mut |_| {}).unwrap();
        assert!(blocking_failures(&cfg).is_empty(), "{:?}", blocking_failures(&cfg));
        let text = build(&cfg).unwrap().shell_text();
        assert!(text.contains("WINEDLLOVERRIDES=d3d12,d3d12core=n,b\n"), "{text}");
        assert!(text.contains(&format!("WINEPREFIX={}\n", prefix.display())), "{text}");
        assert!(text.contains(&format!("{} {} run 'Z:", wine.display(), exe.display())), "{text}");
    }

    #[test]
    fn gpu_and_performance_options_reach_the_run() {
        let h = TempHome::new();
        let (mut cfg, _, exe, proton) = victory_config(&h);
        let gpus = gpu::tests::hybrid_nvidia(&h.path().join("sys"));
        cfg.performance.mangohud = true;
        cfg.performance.gamemode = true;
        cfg.env.insert("PROTON_ENABLE_NVAPI".into(), "0".into());
        let mut tools = perf::Tools::default();
        // GameMode on but not installed: the run goes ahead without it.
        let l = build_with(&cfg, &gpus, &tools).unwrap();
        assert_eq!(l.argv[0], proton.join("proton").to_string_lossy());
        assert_eq!(l.env["__NV_PRIME_RENDER_OFFLOAD"], "1");
        assert_eq!(l.env["MANGOHUD"], "1");
        assert_eq!(l.env["PROTON_ENABLE_NVAPI"], "0", "[env] wins over the preset");
        tools.gamemode = perf::Tool { installed: true, path: Some("/usr/bin/gamemoderun".into()), flatpak: vec![] };
        let l = build_with(&cfg, &gpus, &tools).unwrap();
        assert_eq!(&l.argv[..3], ["/usr/bin/gamemoderun", &*proton.join("proton").to_string_lossy(), "waitforexitandrun"]);
        assert_eq!(l.argv[3], exe.to_string_lossy());
    }

    #[test]
    fn windows_quoting() {
        assert_eq!(windows_quote("run"), "run");
        assert_eq!(windows_quote(""), "\"\"");
        assert_eq!(windows_quote(r"C:\My Games\x.exe"), r#""C:\My Games\x.exe""#);
        assert_eq!(windows_quote(r#"a"b"#), r#""a\"b""#);
        assert_eq!(windows_quote(r"C:\dir with space\"), r#""C:\dir with space\\""#);
    }

    #[test]
    fn quoting() {
        assert_eq!(shell_quote("plain/path-1.exe"), "plain/path-1.exe");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(desktop_quote("/usr/bin/sixlauncher"), "/usr/bin/sixlauncher");
        assert_eq!(desktop_quote("/a b/$x\"y"), r#""/a b/\\$x\\"y""#);
    }

    #[test]
    fn desktop_entry_names_the_game() {
        let h = TempHome::new();
        let (cfg, ..) = victory_config(&h);
        let path = write_desktop_entry(&cfg, &["/usr/bin/sixlauncher".into(), "run".into()]).unwrap();
        let entry = fs::read_to_string(path).unwrap();
        assert!(entry.contains("Name=Test Title (SixLauncher)\n"), "{entry}");
        assert!(entry.contains("Exec=/usr/bin/sixlauncher run\n"), "{entry}");
    }
}

#[cfg(all(test, unix))]
mod custom_tests {
    use super::*;
    use crate::config::BackendKind;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn custom_script_launches_directly() {
        let temp = tempfile::tempdir().unwrap();
        let script = temp.path().join("test.sh");

        fs::write(
            &script,
            "#!/bin/sh\nprintf '%s\\n' \"$@\"\n",
        ).unwrap();

        fs::set_permissions(
            &script,
            fs::Permissions::from_mode(0o755),
        ).unwrap();

        let mut cfg = Config::default();

        cfg.backend.kind = BackendKind::Custom;
        cfg.backend.auto = false;

        cfg.custom.script = Some(script.clone());
        cfg.custom.args = vec![
            "hello".into(),
            "argument with spaces".into(),
        ];

        cfg.env.insert("TEST_MODE".into(), "1".into());

        let launch = build(&cfg).unwrap();

        assert_eq!(
            launch.argv,
            vec![
                script.to_string_lossy().into_owned(),
                "hello".into(),
                "argument with spaces".into(),
            ]
        );

        assert_eq!(launch.cwd, temp.path());
        assert_eq!(launch.env["TEST_MODE"], "1");

        assert!(launch.prefix.is_none());
        assert!(launch.proton.is_none());
        assert!(launch.guard.is_none());
        assert!(launch.streamline.is_none());
    }
    
    #[test]
    fn custom_script_executes_successfully() {
        let temp = tempfile::tempdir().unwrap();
        let script = temp.path().join("test.sh");

        fs::write(
        &script,
        "#!/bin/sh\n\
        echo \"CUSTOM_BACKEND_OK\"\n\
        echo \"ARG=$1\"\n\
        echo \"ENV=$TEST_MODE\"\n\
        echo \"CWD=$(pwd)\"\n",
        ).unwrap();

        fs::set_permissions(
        &script,
        fs::Permissions::from_mode(0o755),
        ).unwrap();

        let mut cfg = Config::default();

        cfg.backend.kind = BackendKind::Custom;
        cfg.backend.auto = false;

        cfg.custom.script = Some(script);
        cfg.custom.args = vec!["hello world".into()];

        cfg.dirs.cache = Some(temp.path().join("cache"));

        cfg.env.insert(
        "TEST_MODE".into(),
        "custom-test".into(),
    );

        assert!(blocking_failures(&cfg).is_empty());
        assert!(!can_prepare(&cfg));
        assert!(!prepare_before_play(&cfg));

        let launch = build(&cfg).unwrap();

        let output = launch.command()
        .unwrap()
        .output()
        .unwrap();

        assert!(output.status.success());

        let stdout = String::from_utf8_lossy(&output.stdout);

        assert!(stdout.contains("CUSTOM_BACKEND_OK"));
        assert!(stdout.contains("ARG=hello world"));
        assert!(stdout.contains("ENV=custom-test"));

        assert!(stdout.contains(&format!(
        "CWD={}",
        temp.path().display()
    )));
}
    #[test]
fn custom_script_missing_is_rejected() {
    let mut cfg = Config::default();

    cfg.backend.kind = BackendKind::Custom;
    cfg.backend.auto = false;

    assert!(!blocking_failures(&cfg).is_empty());
    assert!(build(&cfg).is_err());
}
}