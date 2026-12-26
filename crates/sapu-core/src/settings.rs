//! Your choices, kept in `settings.json` in Sapu's data folder.
//! A missing or unreadable file just means the defaults.

use serde::{Deserialize, Serialize};
use std::path::Path;
use tracing::{info, warn};

/// What a scan does about iCloud, which can be slow: macOS may fetch folder
/// listings from the network.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ICloudScan {
    /// Show everything else first, then add iCloud when it's done.
    #[default]
    Background,
    /// Show results once everything, iCloud included, is scanned.
    Wait,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub icloud_scan: ICloudScan,
}

impl Settings {
    pub fn load() -> Self {
        Self::load_from(&crate::paths::settings_file())
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&crate::paths::settings_file())
    }

    fn load_from(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else { return Self::default() };
        serde_json::from_str(&text).unwrap_or_else(|e| {
            warn!(file = %path.display(), error = %e, "settings unreadable, using defaults");
            Self::default()
        })
    }

    fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?)?;
        std::fs::rename(tmp, path)?;
        info!(settings = ?self, "settings saved");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_bad_files() {
        let file = std::env::temp_dir().join(format!("sapu-settings-{}.json", std::process::id()));
        assert_eq!(Settings::load_from(&file), Settings::default());
        let s = Settings { icloud_scan: ICloudScan::Wait };
        s.save_to(&file).unwrap();
        assert_eq!(Settings::load_from(&file), s);
        std::fs::write(&file, "nonsense").unwrap();
        assert_eq!(Settings::load_from(&file), Settings::default());
        let _ = std::fs::remove_file(&file);
    }
}
