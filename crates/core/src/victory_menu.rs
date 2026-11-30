//! VIctory-NVIDIA's F1 settings menu, in the launcher: the same settings, written to the same
//! file (`victory-settings.txt` in the prefix's `%LOCALAPPDATA%\victory`), which `victory play`
//! applies over its own settings at every start (VIctory-NVIDIA `apps/victory/src/play.rs`).
//!
//! The list of settings, their values and what each does are VIctory-NVIDIA's own
//! (`crates/victory-gpu/src/host/menu.rs`, `ITEMS` and `about_item`, GPL-3.0, commit 41adb551),
//! taken out by `devtools/victory-menu-gen.py` into `victory_menu.json`: run it again after a
//! new VIctory-NVIDIA build changes the menu.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{Config, RunnerKind};

/// One setting: its variable, its name in the menu, its values (`""`: unset, the build's own
/// default) as (value, name), whether a change applies while the game runs, and what it does.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Item {
    pub var: String,
    pub label: String,
    pub values: Vec<(String, String)>,
    pub live: bool,
    pub about: Vec<String>,
}

/// A setting and the value the file holds for it (None: not in the file, the first value is
/// what a start takes).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Setting {
    #[serde(flatten)]
    pub item: Item,
    pub current: Option<String>,
}

/// Every setting of the menu, in its order.
pub fn items() -> Vec<Item> {
    serde_json::from_str(include_str!("victory_menu.json")).expect("victory_menu.json is valid")
}

const HEADER: &str = "# Saved by the F1 menu; applied over the play settings at every start (an empty value: unset).";

/// The settings file of this configuration's prefix: `%LOCALAPPDATA%\victory\victory-settings.txt`
/// of its Windows user (Proton's `steamuser`, else the prefix's first user but Public).
pub fn settings_file(cfg: &Config) -> PathBuf {
    let users = match cfg.runner.kind {
        RunnerKind::Proton => cfg.prefix().join("pfx/drive_c/users"),
        _ => cfg.prefix().join("drive_c/users"),
    };
    let user = std::fs::read_dir(&users)
        .ok()
        .and_then(|dir| {
            let mut names: Vec<String> = dir.filter_map(|e| e.ok()?.file_name().into_string().ok()).collect();
            names.sort();
            names.into_iter().find(|n| n == "steamuser").or_else(|| {
                std::fs::read_dir(&users).ok()?.filter_map(|e| e.ok()?.file_name().into_string().ok()).find(|n| n != "Public")
            })
        })
        .unwrap_or_else(|| "steamuser".to_owned());
    users.join(user).join("AppData/Local/victory/victory-settings.txt")
}

/// The file's settings (the last line of a name wins, as in `victory play`).
pub fn parse(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if let Some((k, v)) = line.split_once('=') {
            let (k, v) = (k.trim().to_owned(), v.trim().to_owned());
            out.retain(|(o, _)| *o != k);
            out.push((k, v));
        }
    }
    out
}

/// Every setting with what `file` holds for it.
pub fn read(file: &Path) -> Vec<Setting> {
    let saved = parse(&std::fs::read_to_string(file).unwrap_or_default());
    items()
        .into_iter()
        .map(|item| {
            let current = saved.iter().find(|(k, _)| *k == item.var).map(|(_, v)| v.clone());
            Setting { item, current }
        })
        .collect()
}

/// Sets `var` to `value` in `file` (an empty value: unset), keeping its other lines.
pub fn write(file: &Path, var: &str, value: &str) -> std::io::Result<()> {
    if !items().iter().any(|i| i.var == var) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("{var} is not a setting of the menu")));
    }
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let mut lines: Vec<String> = text
        .lines()
        .filter(|l| l.split_once('=').is_none_or(|(k, _)| k.trim() != var || l.trim_start().starts_with('#')))
        .map(str::to_owned)
        .collect();
    if !lines.iter().any(|l| l.starts_with("# Saved by the F1 menu")) {
        lines.insert(0, HEADER.to_owned());
    }
    lines.push(format!("{var}={value}"));
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // CRLF, as the menu writes it under Windows.
    std::fs::write(file, lines.join("\r\n") + "\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_has_its_settings_and_each_says_what_it_does() {
        let all = items();
        assert!(all.len() >= 40);
        assert!(all.iter().any(|i| i.var == "VICTORY_MENU_DLSS"));
        assert!(all.iter().all(|i| !i.values.is_empty() && i.about.len() == 3), "every setting has values and three lines");
    }

    #[test]
    fn writing_keeps_the_other_lines_and_the_last_value_wins() {
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join("victory/victory-settings.txt");
        write(&file, "VICTORY_MENU_FRAMEGEN", "2").unwrap();
        write(&file, "VICTORY_MENU_DLSS", "performance").unwrap();
        write(&file, "VICTORY_MENU_FRAMEGEN", "0").unwrap();
        let saved = parse(&std::fs::read_to_string(&file).unwrap());
        assert_eq!(saved, [("VICTORY_MENU_DLSS".to_owned(), "performance".to_owned()), ("VICTORY_MENU_FRAMEGEN".to_owned(), "0".to_owned())]);
        let s = read(&file);
        assert_eq!(s.iter().find(|s| s.item.var == "VICTORY_MENU_DLSS").unwrap().current.as_deref(), Some("performance"));
        assert!(write(&file, "NOT_A_SETTING", "1").is_err());
    }
}
