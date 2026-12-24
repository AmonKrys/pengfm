// SPDX-License-Identifier: GPL-3.0-or-later
//! Local playback preferences; never persist a live stream or a user pause action.
use std::{fs, path::{Path, PathBuf}};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Resume {
    pub version: u32,
    pub library: PathBuf,
    pub folder: Option<String>,
    pub track: PathBuf,
    pub position_secs: f64,
}
impl Resume {
    pub fn load(dir: &Path) -> Result<Option<Self>, String> {
        let raw = match fs::read_to_string(dir.join("playback.toml")) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        let value: Self = toml::from_str(&raw).map_err(|e| e.to_string())?;
        if !value.valid() { return Err("invalid playback state".into()); }
        Ok(Some(value))
    }
    fn valid(&self) -> bool {
        self.version == 1 && self.position_secs.is_finite() && self.position_secs >= 0.0
            && !self.library.as_os_str().is_empty() && !self.track.as_os_str().is_empty()
    }
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        if !self.valid() { return Err("invalid playback state".into()); }
        let raw = toml::to_string(self).map_err(|e| e.to_string())?;
        let temp = dir.join(".playback.toml.tmp");
        fs::write(&temp, raw).map_err(|e| e.to_string())?;
        fs::rename(temp, dir.join("playback.toml")).map_err(|e| e.to_string())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_nonfinite_and_unknown_version() {
        let mut r = Resume { version: 1, library: "/music".into(), folder: None,
            track: "/music/a.flac".into(), position_secs: 5.0 };
        assert!(r.valid()); r.position_secs = f64::NAN; assert!(!r.valid());
        r.position_secs = 0.0; r.version = 2; assert!(!r.valid());
    }
}
