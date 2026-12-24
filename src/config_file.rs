// SPDX-License-Identifier: GPL-3.0-or-later
//! Persistent user configuration (`<data_dir>/config.toml`) and Linux folder discovery
//! for PengVIn's native Mods menu (`Music folder`).

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const AUDIO_EXTS: &[&str] = &["mp3", "flac", "wav", "ogg", "m4a", "aac", "alac"];

const CONFIG_HEADER: &str = r#"# PengFM configuration (local FM radio station for PengVIn)
#
# Select your music folder in PengVIn:
#   PengVIn Launcher -> Mods -> PengFM -> "Music folder"
#   (or Pause -> Settings -> PengVIn -> Mods -> PengFM)
#
# When "Custom (config.toml)" is selected, PengFM loads tracks from `music_dir` below.

"#;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct UserConfig {
    pub station_name: String,
    pub music_dir: String,
    pub recursive: bool,
    pub logo_path: String,
}

impl Default for UserConfig {
    fn default() -> Self {
        Self {
            station_name: "PengFM".to_owned(),
            music_dir: String::new(),
            recursive: true,
            logo_path: String::new(),
        }
    }
}

/// One selectable music folder surfaced exclusively in PengVIn's Mods menu (`ConfigKind::Choice`).
#[derive(Clone, Debug)]
pub struct FolderPreset {
    pub label: String,
    /// `None` means "use `music_dir` from `config.toml`".
    pub path: Option<PathBuf>,
}

impl UserConfig {
    pub fn load_or_create(data_dir: &Path) -> (Self, Option<String>) {
        let _ = fs::create_dir_all(data_dir);
        let path = data_dir.join("config.toml");
        if !path.exists() {
            let defaults = Self::default();
            let _ = defaults.save(data_dir);
            let default_music = data_dir.join("music");
            let _ = fs::create_dir_all(&default_music);
            return (defaults, None);
        }

        match fs::read_to_string(&path) {
            Ok(raw) => match toml::from_str::<Self>(&raw) {
                Ok(mut cfg) => {
                    if cfg.station_name.trim().is_empty() {
                        cfg.station_name = "PengFM".to_owned();
                    }
                    (cfg, None)
                }
                Err(err) => (
                    Self::default(),
                    Some(format!("PengFM: failed to parse {}: {err}", path.display())),
                ),
            },
            Err(err) => (
                Self::default(),
                Some(format!("PengFM: failed to read {}: {err}", path.display())),
            ),
        }
    }

    pub fn save(&self, data_dir: &Path) -> Result<(), String> {
        fs::create_dir_all(data_dir).map_err(|e| format!("create data dir: {e}"))?;
        let body = toml::to_string_pretty(self).map_err(|e| format!("serialize toml: {e}"))?;
        let content = format!("{CONFIG_HEADER}{body}");
        let path = data_dir.join("config.toml");
        let tmp = data_dir.join(".config.toml.tmp");
        fs::write(&tmp, content).map_err(|e| format!("write {}: {e}", tmp.display()))?;
        fs::rename(&tmp, &path).map_err(|e| format!("save {}: {e}", path.display()))
    }

    pub fn resolved_music_dir(&self, data_dir: &Path) -> PathBuf {
        if self.music_dir.is_empty() {
            let dir = data_dir.join("music");
            let _ = fs::create_dir_all(&dir);
            return dir;
        }
        expand_tilde(&self.music_dir)
    }

    pub fn load_custom_logo(&self) -> Option<Vec<u8>> {
        let trimmed = self.logo_path.trim();
        if trimmed.is_empty() {
            return None;
        }
        let path = expand_tilde(trimmed);
        let meta = fs::metadata(&path).ok()?;
        if !meta.is_file() || meta.len() == 0 || meta.len() > 4 * 1024 * 1024 { return None; }
        let bytes = fs::read(path).ok()?;
        (bytes.len() <= 4 * 1024 * 1024 && !bytes.is_empty()).then_some(bytes)
    }
}

fn has_audio_shallow(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|e| {
        let p = e.path();
        p.is_file()
            && p.extension()
                .and_then(|x| x.to_str())
                .is_some_and(|ext| AUDIO_EXTS.iter().any(|s| ext.eq_ignore_ascii_case(s)))
    })
}

/// Fixed index for the default package folder (`data/pengfm/music`).
pub const DEFAULT_PRESET_INDEX: u32 = 0;
/// Fixed index for the custom folder saved in `config.toml` (never shifts when subfolders change).
pub const CUSTOM_PRESET_INDEX: u32 = 1;

/// Parses `XDG_MUSIC_DIR="..."` from `~/.config/user-dirs.dirs` so any OS language is supported.
pub fn parse_xdg_music_dir(contents: &str, home: &Path) -> Option<PathBuf> {
    for raw in contents.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(rest) = line.strip_prefix("XDG_MUSIC_DIR=") else {
            continue;
        };
        let val = rest.trim().trim_matches('"').trim_matches('\'');
        if val.is_empty() {
            return None;
        }
        let resolved = if let Some(sub) = val.strip_prefix("$HOME/") {
            home.join(sub)
        } else if val == "$HOME" {
            home.to_path_buf()
        } else {
            expand_tilde(val)
        };
        return Some(resolved);
    }
    None
}

fn read_xdg_music_dir(home: &Path) -> Option<PathBuf> {
    let cfg_home = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    let text = fs::read_to_string(cfg_home.join("user-dirs.dirs")).ok()?;
    parse_xdg_music_dir(&text, home)
}

fn collect_mounted_music_dirs(out: &mut Vec<(String, PathBuf)>) {
    let user = std::env::var("USER").ok().filter(|s| !s.is_empty());
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(u) = &user {
        roots.push(PathBuf::from("/run/media").join(u));
        roots.push(PathBuf::from("/media").join(u));
    }
    roots.push(PathBuf::from("/mnt"));

    for mount_root in roots {
        let Ok(mounts) = fs::read_dir(&mount_root) else {
            continue;
        };
        let mut sorted: Vec<PathBuf> = mounts
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        sorted.sort();
        for vol in sorted.into_iter().take(6) {
            let vol_name = vol
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("drive");
            for rel in ["Music", "Músicas", "Musicas"] {
                let cand = vol.join(rel);
                if cand.is_dir() {
                    out.push((format!("{vol_name}/{rel}"), cand));
                }
            }
            // Dual-boot Windows drives: <drive>/Users/<name>/Music
            let users_dir = vol.join("Users");
            if let Ok(users) = fs::read_dir(&users_dir) {
                let mut udirs: Vec<PathBuf> = users
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_dir())
                    .collect();
                udirs.sort();
                for udir in udirs.into_iter().take(4) {
                    let uname = udir.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    if matches!(uname, "" | "Public" | "Default" | "Default User" | "All Users") {
                        continue;
                    }
                    let win_music = udir.join("Music");
                    if win_music.is_dir() && has_audio_shallow(&win_music) {
                        out.push((format!("Windows ({uname}/Music)"), win_music));
                    }
                }
            }
        }
    }
}

/// Discovers real existing music folders on Linux for PengVIn's Launcher & Pause Menu selector.
///
/// Indices `0` (default folder) and `1` (custom `config.toml` folder) are always pinned at the
/// top so creating/deleting subfolders never shifts a saved custom folder choice.
pub fn discover_folder_presets(data_dir: &Path) -> Vec<FolderPreset> {
    let default_dir = data_dir.join("music");
    let mut out = vec![
        FolderPreset {
            label: "Default folder (data/pengfm/music)".to_owned(),
            path: Some(default_dir.clone()),
        },
        FolderPreset {
            label: "Custom (config.toml)".to_owned(),
            path: None,
        },
    ];

    let mut seen: Vec<PathBuf> = vec![default_dir];
    let mut push_unique = |label: String, path: PathBuf| {
        if path.is_dir() && !seen.contains(&path) && out.len() < 30 {
            seen.push(path.clone());
            out.push(FolderPreset {
                label,
                path: Some(path),
            });
        }
    };

    let mut sub_candidates: Vec<(String, PathBuf, bool)> = Vec::new();

    if let Some(home) = home_dir() {
        if let Some(xdg_music) = read_xdg_music_dir(&home)
            && xdg_music.is_dir()
        {
            let lbl = xdg_music
                .strip_prefix(&home)
                .ok()
                .and_then(|r| r.to_str())
                .map_or_else(|| xdg_music.display().to_string(), |r| format!("~/{r}"));
            push_unique(lbl.clone(), xdg_music.clone());
            sub_candidates.push((lbl, xdg_music, true));
        }

        for (rel, label, include_all_subs) in [
            ("Músicas", "~/Músicas", true),
            ("Music", "~/Music", true),
            ("Musicas", "~/Musicas", true),
            ("Downloads", "~/Downloads", false),
            ("Área de trabalho", "~/Área de trabalho", false),
            ("Desktop", "~/Desktop", false),
        ] {
            let p = home.join(rel);
            if p.is_dir() {
                push_unique(label.to_owned(), p.clone());
                sub_candidates.push((label.to_owned(), p, include_all_subs));
            }
        }
    }

    let mut mounted = Vec::new();
    collect_mounted_music_dirs(&mut mounted);
    for (lbl, path) in mounted {
        push_unique(lbl, path);
    }

    // Subfolders come last so creating or removing one never shifts core presets.
    for (label, parent, include_all_subs) in sub_candidates {
        if let Ok(entries) = fs::read_dir(&parent) {
            let mut subs: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|sub| {
                    sub.is_dir()
                        && sub
                            .file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| !n.starts_with('.'))
                        && (include_all_subs || has_audio_shallow(sub))
                })
                .collect();
            subs.sort();
            for sub in subs.into_iter().take(10) {
                if let Some(name) = sub.file_name().and_then(|n| n.to_str()) {
                    push_unique(format!("{label}/{name}"), sub);
                }
            }
        }
    }

    out
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var("HOME")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

pub fn expand_tilde(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && let Ok(home) = std::env::var("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    if raw == "~"
        && let Ok(home) = std::env::var("HOME")
    {
        return PathBuf::from(home);
    }
    PathBuf::from(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_saves_and_reloads_config() {
        let tmp = std::env::temp_dir().join(format!("pengfm_cfg_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let (mut cfg, err) = UserConfig::load_or_create(&tmp);
        assert!(err.is_none());
        assert_eq!(cfg.station_name, "PengFM");
        assert!(cfg.recursive);
        assert!(tmp.join("config.toml").exists());
        assert!(tmp.join("music").is_dir());

        cfg.music_dir = "/tmp/my_music".to_owned();
        cfg.save(&tmp).unwrap();

        let (reloaded, err2) = UserConfig::load_or_create(&tmp);
        assert!(err2.is_none());
        assert_eq!(reloaded.music_dir, "/tmp/my_music");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn discovers_folder_presets_with_stable_default_and_custom_indices() {
        let tmp = std::env::temp_dir().join(format!("pengfm_preset_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let _ = fs::create_dir_all(tmp.join("music"));
        let presets = discover_folder_presets(&tmp);
        assert!(presets.len() >= 2);
        assert_eq!(
            presets[DEFAULT_PRESET_INDEX as usize].path.as_deref(),
            Some(tmp.join("music").as_path())
        );
        assert!(presets[CUSTOM_PRESET_INDEX as usize].path.is_none());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn parses_xdg_music_dir_across_languages() {
        let home = Path::new("/home/player");
        let sample = "# comment\nXDG_DESKTOP_DIR=\"$HOME/Desktop\"\nXDG_MUSIC_DIR=\"$HOME/Músicas\"\n";
        assert_eq!(
            parse_xdg_music_dir(sample, home),
            Some(PathBuf::from("/home/player/Músicas"))
        );
        let abs = "XDG_MUSIC_DIR=\"/mnt/data/Musik\"\n";
        assert_eq!(
            parse_xdg_music_dir(abs, home),
            Some(PathBuf::from("/mnt/data/Musik"))
        );
    }

    #[test]
    fn preserves_whitespace_in_picked_folder_name_after_reload() {
        let dir = std::env::temp_dir().join(format!("pengfm-space-{}", std::process::id()));
        let music = dir.join("Music ");
        fs::create_dir_all(&music).unwrap();
        let cfg = UserConfig {
            music_dir: music.to_str().unwrap().to_owned(),
            ..Default::default()
        };
        cfg.save(&dir).unwrap();
        let (reloaded, error) = UserConfig::load_or_create(&dir);
        let resolved = reloaded.resolved_music_dir(&dir);
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(error, None);
        assert_eq!(resolved, music);
    }
}
