//! Desktop notifications: what changed since the launcher last looked.
//!
//! Two things are worth a notification, each with its own switch in the configuration
//! (`[notifications]`, see [`crate::config::NotificationsSection`]):
//!
//! - **runtimes**: a new build of VIctory or XCL is published (see [`crate::update`]);
//! - **app**: a new version of SixLauncher is released (see [`crate::selfupdate`]).
//!
//! What was last seen is kept in `~/.local/state/sixlauncher/notifications.json`. The first
//! look only records a baseline, so nobody gets a pile of notifications on the first start,
//! and the baseline moves on even while a switch is off, so turning it back on does not
//! announce old news. This module only decides *what* to say; the window words it in the
//! player's language and shows it.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{BackendKind, NotificationsSection};
use crate::update::Manifest;
use crate::{paths, selfupdate, update};

/// What the launcher last saw. Every field is optional, so an older or damaged file only
/// means a new baseline.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Seen {
    /// The newest published commit of each backend, by name.
    pub runtimes: BTreeMap<String, String>,
    /// The newest SixLauncher version already announced.
    pub app: Option<String>,
}

/// One notification, for the window to word.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Event {
    /// A new build of `backend` is published (`commit`, from `repo`, the tracker's `effort`).
    Runtime { backend: BackendKind, commit: String, repo: Option<String>, effort: Option<String> },
    /// SixLauncher `version` is released; this copy is `current`.
    App { version: String, current: String },
}

/// The builds published since the last look. `installed` gives the commit installed for a
/// backend: a build the player already has is no news. A build VirusTotal flagged is never
/// announced (the launcher refuses to install it anyway).
pub fn new_runtimes(seen: &BTreeMap<String, String>, manifest: &Manifest, installed: impl Fn(BackendKind) -> Option<String>) -> Vec<Event> {
    BackendKind::ALL
        .into_iter()
        .filter_map(|kind| {
            let asset = manifest.asset(kind)?;
            let before = seen.get(kind.name())?;
            let flagged = asset.virustotal.as_ref().is_some_and(|s| s.verdict == "flagged");
            let fresh = *before != asset.commit && installed(kind).as_deref() != Some(asset.commit.as_str());
            (fresh && !flagged).then(|| Event::Runtime {
                backend: kind,
                commit: asset.commit.clone(),
                repo: asset.repo.clone(),
                effort: asset.effort.clone(),
            })
        })
        .collect()
}

/// A newer SixLauncher than `current`, unless `latest` was already announced.
pub fn new_app(seen: Option<&str>, latest: &str, current: &str) -> Option<Event> {
    let latest = latest.trim_start_matches('v');
    let newer = selfupdate::compare(latest, current) == Some(Ordering::Greater);
    (newer && seen != Some(latest)).then(|| Event::App { version: latest.to_string(), current: current.to_string() })
}

/// What was read this time; None for what could not be read (it keeps its baseline).
#[derive(Default)]
pub struct Sources<'a> {
    pub runtimes: Option<&'a Manifest>,
    /// The commit installed for each backend.
    pub installed: BTreeMap<String, String>,
    /// The newest SixLauncher release and this copy's version.
    pub app: Option<(&'a str, &'a str)>,
}

/// Compares `sources` with `seen`, moves `seen` on, and returns what the switches allow.
pub fn check(settings: &NotificationsSection, seen: &mut Seen, sources: &Sources) -> Vec<Event> {
    let mut events = Vec::new();

    if let Some(manifest) = sources.runtimes {
        if settings.runtimes {
            events.extend(new_runtimes(&seen.runtimes, manifest, |k| sources.installed.get(k.name()).cloned()));
        }
        for kind in BackendKind::ALL {
            if let Some(asset) = manifest.asset(kind) {
                seen.runtimes.insert(kind.name().into(), asset.commit.clone());
            }
        }
    }

    if let Some(event) = sources.app.and_then(|(latest, current)| new_app(seen.app.as_deref(), latest, current)) {
        if let Event::App { version, .. } = &event {
            seen.app = Some(version.clone());
        }
        if settings.app {
            events.push(event);
        }
    }
    events
}

pub fn state_file() -> PathBuf {
    paths::state_dir().join("notifications.json")
}

pub fn load_seen(path: &Path) -> Seen {
    fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_seen(path: &Path, seen: &Seen) -> crate::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(seen).map_err(|e| crate::Error::Config(e.to_string()))?;
    fs::write(path, text)?;
    Ok(())
}

/// Reads the runtimes and the newest SixLauncher (each that fails is skipped),
/// and returns what is new for a copy at version `current`. Slow: call it off the UI thread.
pub fn poll(settings: &NotificationsSection, current: &str) -> Vec<Event> {
    let manifest = update::fetch_manifest().ok();
    let app = selfupdate::fetch_manifest().ok().flatten();
    let installed = BackendKind::ALL
        .into_iter()
        .filter_map(|k| update::installed_commit(k, &update::install_dir(k)).map(|c| (k.name().to_string(), c)))
        .collect();
    let sources = Sources {
        runtimes: manifest.as_ref(),
        installed,
        app: app.as_ref().map(|m| (m.version.as_str(), current)),
    };
    let path = state_file();
    let mut seen = load_seen(&path);
    let before = seen.clone();
    let events = check(settings, &mut seen, &sources);
    if seen != before {
        let _ = save_seen(&path, &seen);
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::{Asset, Scan};

    fn asset(commit: &str, verdict: Option<&str>) -> Asset {
        Asset {
            file: "x.tar.gz".into(),
            sha256: "0".repeat(64),
            size: 1,
            commit: commit.into(),
            repo: Some("o/victory".into()),
            effort: Some("VIctory".into()),
            virustotal: verdict.map(|v| Scan { verdict: v.into(), scanned_at: None, files: vec![], note: None }),
            card: None,
        }
    }

    fn manifest(victory: Option<Asset>, xcl: Option<Asset>) -> Manifest {
        Manifest { schema: 1, published_at: None, run_url: None, victory, xcl, scarlett: None, recommended: None, builds: vec![], candidates: vec![], missing: false }
    }

    #[test]
    fn a_new_build_is_news_unless_installed_or_flagged() {
        let seen: BTreeMap<String, String> = [("victory".into(), "old".into()), ("xcl".into(), "x1".into())].into();
        let m = manifest(Some(asset("new", Some("clean"))), Some(asset("x1", None)));
        let events = new_runtimes(&seen, &m, |_| None);
        assert_eq!(events.len(), 1);
        assert!(matches!(&events[0], Event::Runtime { backend: BackendKind::Victory, commit, .. } if commit == "new"));

        assert!(new_runtimes(&seen, &m, |_| Some("new".into())).is_empty());
        let flagged = manifest(Some(asset("new", Some("flagged"))), None);
        assert!(new_runtimes(&seen, &flagged, |_| None).is_empty());
        // No baseline for a backend: nothing to compare with.
        assert!(new_runtimes(&BTreeMap::new(), &m, |_| None).is_empty());
    }

    #[test]
    fn a_new_version_once() {
        assert!(matches!(new_app(None, "v0.1.60", "0.1.57"), Some(Event::App { version, .. }) if version == "0.1.60"));
        assert_eq!(new_app(Some("0.1.60"), "v0.1.60", "0.1.57"), None);
        assert_eq!(new_app(None, "0.1.57", "0.1.57"), None);
        assert_eq!(new_app(None, "0.1.50", "0.1.57"), None);
    }

    #[test]
    fn first_look_is_a_baseline_then_news() {
        let all = NotificationsSection::default();
        let mut seen = Seen::default();
        let m1 = manifest(Some(asset("v1", None)), None);
        let events = check(&all, &mut seen, &Sources { runtimes: Some(&m1), ..Default::default() });
        assert!(events.is_empty(), "{events:?}");
        assert_eq!(seen.runtimes.get("victory").map(String::as_str), Some("v1"));

        let m2 = manifest(Some(asset("v2", None)), None);
        let sources = Sources { runtimes: Some(&m2), app: Some(("0.2.0", "0.1.0")), ..Default::default() };
        let events = check(&all, &mut seen.clone(), &sources);
        let kinds: Vec<&str> = events
            .iter()
            .map(|e| match e {
                Event::Runtime { .. } => "runtime",
                Event::App { .. } => "app",
            })
            .collect();
        assert_eq!(kinds, ["runtime", "app"]);

        // Each switch silences its own kind, and the baseline still moves on.
        let none = NotificationsSection { runtimes: false, app: false };
        let mut quiet = seen.clone();
        assert!(check(&none, &mut quiet, &sources).is_empty());
        assert_eq!(quiet.app.as_deref(), Some("0.2.0"));
        assert_eq!(quiet.runtimes.get("victory").map(String::as_str), Some("v2"));
        assert!(check(&all, &mut quiet, &sources).is_empty());

        let only_app = NotificationsSection { runtimes: false, app: true };
        assert_eq!(check(&only_app, &mut seen.clone(), &sources).len(), 1);
    }

    #[test]
    fn the_state_file_round_trips_and_survives_damage() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("s/notifications.json");
        assert_eq!(load_seen(&path), Seen::default());
        let seen = Seen { runtimes: [("xcl".into(), "c".into())].into(), app: Some("0.1.2".into()) };
        save_seen(&path, &seen).unwrap();
        assert_eq!(load_seen(&path), seen);
        fs::write(&path, "{not json").unwrap();
        assert_eq!(load_seen(&path), Seen::default());
    }
}
