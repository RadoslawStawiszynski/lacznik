//! Profiles and settings on disk (`config.toml`). Contains **no secrets**.

use crate::i18n::Lang;
use crate::model::Profile;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Settings {
    #[serde(default)]
    pub theme: Theme,
    #[serde(default)]
    pub lang: Lang,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Config {
    #[serde(default)]
    pub settings: Settings,
    #[serde(default, rename = "profile")]
    pub profiles: Vec<Profile>,
}

/// Where Łącznik keeps its files. `LACZNIK_HOME` overrides everything (tests, demos).
#[derive(Debug, Clone)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
}

impl Paths {
    pub fn discover() -> Paths {
        if let Ok(home) = std::env::var("LACZNIK_HOME") {
            let p = PathBuf::from(home);
            return Paths { config_dir: p.clone(), data_dir: p };
        }
        let cfg = dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("lacznik");
        let data = dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("lacznik");
        Paths { config_dir: cfg, data_dir: data }
    }

    pub fn in_dir(dir: &Path) -> Paths {
        Paths { config_dir: dir.to_path_buf(), data_dir: dir.to_path_buf() }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }

    pub fn vault_file(&self) -> PathBuf {
        self.config_dir.join("vault.json")
    }

    pub fn history_file(&self) -> PathBuf {
        self.data_dir.join("history.jsonl")
    }
}

impl Config {
    pub fn load(paths: &Paths) -> anyhow::Result<Config> {
        let f = paths.config_file();
        if !f.exists() {
            return Ok(Config::default());
        }
        let text = std::fs::read_to_string(&f)?;
        Ok(toml::from_str(&text)?)
    }

    pub fn save(&self, paths: &Paths) -> anyhow::Result<()> {
        std::fs::create_dir_all(&paths.config_dir)?;
        let f = paths.config_file();
        let tmp = f.with_extension("toml.tmp");
        std::fs::write(&tmp, toml::to_string_pretty(self)?)?;
        std::fs::rename(tmp, f)?;
        Ok(())
    }

    pub fn find(&self, name_or_id: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.id == name_or_id).or_else(|| self.profiles.iter().find(|p| p.name == name_or_id))
    }

    /// Insert or replace (by id).
    pub fn upsert(&mut self, p: Profile) {
        match self.profiles.iter_mut().find(|x| x.id == p.id) {
            Some(slot) => *slot = p,
            None => self.profiles.push(p),
        }
    }

    pub fn remove(&mut self, id: &str) {
        self.profiles.retain(|p| p.id != id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DbKind, TlsMode};

    #[test]
    fn round_trip_has_no_password_field() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::in_dir(dir.path());
        let mut cfg = Config::default();
        let mut p = Profile::new("prod", DbKind::Postgres);
        p.user = "app".into();
        p.tls = TlsMode::VerifyFull;
        cfg.upsert(p.clone());
        cfg.save(&paths).unwrap();

        let raw = std::fs::read_to_string(paths.config_file()).unwrap();
        assert!(!raw.to_lowercase().contains("password"), "config must never contain a password field:\n{raw}");

        let back = Config::load(&paths).unwrap();
        assert_eq!(back.profiles, vec![p]);
        assert!(back.profiles[0].read_only, "profiles are read-only by default");
        assert!(back.find("prod").is_some());
    }

    #[test]
    fn upsert_replaces_by_id() {
        let mut cfg = Config::default();
        let mut p = Profile::new("a", DbKind::Sqlite);
        cfg.upsert(p.clone());
        p.name = "renamed".into();
        cfg.upsert(p);
        assert_eq!(cfg.profiles.len(), 1);
        assert_eq!(cfg.profiles[0].name, "renamed");
    }
}
