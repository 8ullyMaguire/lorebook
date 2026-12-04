//! Layered profiles.
//!
//! A profile is data, not code: keys, views and UI settings live in TOML so a
//! user can copy one between machines. Precedence is fixed and documented:
//!
//! 1. global: `$XDG_CONFIG_HOME/lorebook/profile.toml`
//! 2. library: `<library>/.lorebook/profile.toml`
//!
//! Later layers override scalar settings; maps merge key-by-key; views merge
//! by `name`, so a library can retune one view without redeclaring the rest.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub ui: Ui,
    pub keys: BTreeMap<String, String>,
    pub views: Vec<View>,
    /// Sections a plugin owns. Unknown keys are preserved rather than rejected,
    /// so installing a plugin never invalidates a profile written for it.
    #[serde(flatten)]
    pub extra: BTreeMap<String, toml::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ui {
    pub theme: String,
    pub density: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, toml::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub name: String,
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub columns: Vec<String>,
    #[serde(default)]
    pub sort: Option<String>,
    #[serde(default)]
    pub group_by: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, toml::Value>,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            theme: "system".into(),
            density: "comfortable".into(),
            extra: BTreeMap::new(),
        }
    }
}

/// A layer as read from disk. Every scalar is optional so "absent" and
/// "explicitly set to the default" stay distinguishable while merging.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawProfile {
    #[serde(default)]
    ui: Option<RawUi>,
    #[serde(default)]
    keys: BTreeMap<String, String>,
    #[serde(default)]
    views: Vec<View>,
    #[serde(flatten)]
    extra: BTreeMap<String, toml::Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawUi {
    #[serde(default)]
    theme: Option<String>,
    #[serde(default)]
    density: Option<String>,
    #[serde(flatten)]
    extra: BTreeMap<String, toml::Value>,
}

/// Default global profile path (`$XDG_CONFIG_HOME/lorebook/profile.toml`).
pub fn global_profile_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(dirs::config_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("lorebook").join("profile.toml")
}

/// A library's profile path.
pub fn library_profile_path(library: &Path) -> PathBuf {
    library.join(".lorebook").join("profile.toml")
}

/// Load and merge two profile *files*. Missing files are empty layers; a
/// malformed file is an error naming the path.
pub fn load(global_file: &Path, library_file: &Path) -> Result<Profile, ProfileError> {
    let mut profile = Profile::default();
    if global_file.exists() {
        merge(&mut profile, &read(global_file)?);
    }
    if library_file.exists() {
        merge(&mut profile, &read(library_file)?);
    }
    Ok(profile)
}

/// Load using the conventional paths for `library`.
pub fn load_for(library: &Path) -> Result<Profile, ProfileError> {
    load(&global_profile_path(), &library_profile_path(library))
}

/// Write a profile to `path`, creating its parent directory.
pub fn export(profile: &Profile, path: &Path) -> Result<(), ProfileError> {
    let text = toml::to_string_pretty(profile).map_err(|e| ProfileError::Write(e.to_string()))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| ProfileError::Write(format!("{}: {e}", parent.display())))?;
    }
    std::fs::write(path, text).map_err(|e| ProfileError::Write(format!("{}: {e}", path.display())))
}

fn read(path: &Path) -> Result<RawProfile, ProfileError> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| ProfileError::Read(format!("{}: {e}", path.display())))?;
    toml::from_str(&text).map_err(|e| ProfileError::Parse(format!("{}: {e}", path.display())))
}

fn merge(profile: &mut Profile, layer: &RawProfile) {
    if let Some(ui) = &layer.ui {
        if let Some(theme) = &ui.theme {
            profile.ui.theme = theme.clone();
        }
        if let Some(density) = &ui.density {
            profile.ui.density = density.clone();
        }
        for (key, value) in &ui.extra {
            profile.ui.extra.insert(key.clone(), value.clone());
        }
    }
    for (key, command) in &layer.keys {
        profile.keys.insert(key.clone(), command.clone());
    }
    for view in &layer.views {
        match profile.views.iter_mut().find(|v| v.name == view.name) {
            Some(existing) => *existing = view.clone(),
            None => profile.views.push(view.clone()),
        }
    }
    for (key, value) in &layer.extra {
        profile.extra.insert(key.clone(), value.clone());
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("read profile: {0}")]
    Read(String),
    #[error("parse profile: {0}")]
    Parse(String),
    #[error("write profile: {0}")]
    Write(String),
}
