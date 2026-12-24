// SPDX-License-Identifier: GPL-3.0-or-later
use std::{fs, io::Write, path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};
use pengvin_mod::{Host, LogLevel};

pub struct Diagnostics { path: PathBuf, host: Host, warned: bool }
impl Diagnostics {
    pub fn new(dir: &Path, host: Host) -> Self {
        Self { path: dir.join("pengfm-diagnostics.log"), host, warned: false }
    }
    pub fn event(&mut self, name: &str, detail: &str) {
        let result = (|| -> std::io::Result<()> {
            if fs::metadata(&self.path).is_ok_and(|m| m.len() >= 4 * 1024 * 1024) {
                fs::rename(&self.path, self.path.with_extension("previous.log"))?;
            }
            let mut file = fs::OpenOptions::new().create(true).append(true).open(&self.path)?;
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
            writeln!(file, "{now}\t{name}\t{}", detail.replace(['\r', '\n', '\t'], " "))
        })();
        if let Err(err) = result {
            if !self.warned { self.host.log(LogLevel::Warn, &format!("PengFM diagnostic write failed: {err}")); }
            self.warned = true;
        } else { self.warned = false; }
    }
}
