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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub ui: Ui,
    pub keys: BTreeMap<String, String>,
    pub views: Vec<View>,
    #[serde(default)]
    pub colors: Vec<ColorRule>,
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
    /// `left`, `right` or `hidden`. The detail pane follows the library page.
    pub pane_layout: String,
    /// Detail-pane width in CSS pixels; the UI clamps it for safety.
    pub pane_width: u16,
    /// Display templates for built-in columns, keyed by column name. Empty
    /// means the raw value is shown.
    #[serde(default)]
    pub column_templates: BTreeMap<String, String>,
    /// Default path template for `builtin.save_to_disk`.
    #[serde(default = "default_save_template")]
    pub save_template: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, toml::Value>,
}

/// One conditional colouring rule. `op` is a small condition builder rather
/// than an expression language: it can be compared, contained, and ordered
/// numerically, which covers status, rating and count columns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColorRule {
    pub column: String,
    #[serde(default)]
    pub op: ColorOp,
    pub value: String,
    pub color: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorOp {
    /// Exact string equality.
    #[default]
    Eq,
    /// Case-insensitive substring.
    Contains,
    /// Numeric `value >= rule.value`.
    Gte,
    /// Numeric `value <= rule.value`.
    Lte,
}

impl ColorRule {
    pub fn matches(&self, raw: &str) -> bool {
        match self.op {
            ColorOp::Eq => raw == self.value,
            ColorOp::Contains => raw.to_lowercase().contains(&self.value.to_lowercase()),
            ColorOp::Gte => numbers(raw, &self.value).is_some_and(|(a, b)| a >= b),
            ColorOp::Lte => numbers(raw, &self.value).is_some_and(|(a, b)| a <= b),
        }
    }
}

fn numbers(a: &str, b: &str) -> Option<(f64, f64)> {
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

/// The five `reading_status` rules the specification ships as defaults.
pub fn default_colors() -> Vec<ColorRule> {
    [
        ("Unread", "#abb2bf"),
        ("Read", "#98c379"),
        ("Want To Read", "#61afef"),
        ("Currently Reading", "#e5c07b"),
        ("Did Not Finish", "#e06c75"),
    ]
    .into_iter()
    .map(|(value, color)| ColorRule {
        column: "reading_status".into(),
        op: ColorOp::Eq,
        value: value.into(),
        color: color.into(),
    })
    .collect()
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            ui: Ui::default(),
            keys: BTreeMap::new(),
            views: Vec::new(),
            colors: default_colors(),
            extra: BTreeMap::new(),
        }
    }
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

fn default_save_template() -> String {
    "{authors}/{title}".into()
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            theme: "system".into(),
            density: "comfortable".into(),
            pane_layout: "right".into(),
            pane_width: 352,
            column_templates: BTreeMap::new(),
            save_template: default_save_template(),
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
    #[serde(default)]
    colors: Vec<ColorRule>,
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
    #[serde(default)]
    pane_layout: Option<String>,
    #[serde(default)]
    pane_width: Option<u16>,
    #[serde(default)]
    column_templates: BTreeMap<String, String>,
    #[serde(default)]
    save_template: Option<String>,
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

/// Upsert one view in the profile file at `path`, preserving every other
/// section of that file. This is the view editor's write path: it must not
/// flatten a layered profile into one file.
pub fn save_view(path: &Path, view: &View) -> Result<(), ProfileError> {
    let mut root = if path.exists() {
        let text = std::fs::read_to_string(path)
            .map_err(|e| ProfileError::Read(format!("{}: {e}", path.display())))?;
        toml::from_str::<toml::Value>(&text)
            .map_err(|e| ProfileError::Parse(format!("{}: {e}", path.display())))?
    } else {
        toml::Value::Table(toml::map::Map::new())
    };
    let table = root
        .as_table_mut()
        .ok_or_else(|| ProfileError::Parse(format!("{}: not a TOML table", path.display())))?;
    let views = table
        .entry("views")
        .or_insert_with(|| toml::Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or_else(|| ProfileError::Parse(format!("{}: views is not an array", path.display())))?;
    let mut value = toml::map::Map::new();
    value.insert("name".into(), toml::Value::String(view.name.clone()));
    value.insert("query".into(), toml::Value::String(view.query.clone()));
    value.insert(
        "columns".into(),
        toml::Value::Array(
            view.columns
                .iter()
                .map(|column| toml::Value::String(column.clone()))
                .collect(),
        ),
    );
    if let Some(sort) = &view.sort {
        value.insert("sort".into(), toml::Value::String(sort.clone()));
    }
    if let Some(group_by) = &view.group_by {
        value.insert("groupBy".into(), toml::Value::String(group_by.clone()));
    }
    let value = toml::Value::Table(value);
    match views
        .iter_mut()
        .find(|existing| existing.get("name").and_then(toml::Value::as_str) == Some(&view.name))
    {
        Some(existing) => *existing = value,
        None => views.push(value),
    }
    let text = toml::to_string_pretty(&root)
        .map_err(|e| ProfileError::Write(format!("{}: {e}", path.display())))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| ProfileError::Write(format!("{}: {e}", parent.display())))?;
    }
    std::fs::write(path, text).map_err(|e| ProfileError::Write(format!("{}: {e}", path.display())))
}

/// Reorder the `[[views]]` array in `path` without touching any other
/// section. The order must name every view exactly once; an unknown or missing
/// name is refused before the file is written.
pub fn reorder_views(path: &Path, names: &[String]) -> Result<(), ProfileError> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| ProfileError::Read(format!("{}: {e}", path.display())))?;
    let mut root = toml::from_str::<toml::Value>(&text)
        .map_err(|e| ProfileError::Parse(format!("{}: {e}", path.display())))?;
    let views = root
        .as_table_mut()
        .and_then(|table| table.get_mut("views"))
        .and_then(toml::Value::as_array_mut)
        .ok_or_else(|| ProfileError::Parse(format!("{}: views is not an array", path.display())))?;
    if views.len() != names.len() {
        return Err(ProfileError::Parse(format!(
            "{}: order must name all {} views",
            path.display(),
            views.len()
        )));
    }
    let mut by_name = BTreeMap::new();
    for view in views.iter() {
        let name = view
            .get("name")
            .and_then(toml::Value::as_str)
            .ok_or_else(|| ProfileError::Parse(format!("{}: view has no name", path.display())))?
            .to_string();
        if by_name.insert(name.clone(), view.clone()).is_some() {
            return Err(ProfileError::Parse(format!(
                "{}: duplicate view {name:?}",
                path.display()
            )));
        }
    }
    let mut reordered = Vec::with_capacity(views.len());
    for name in names {
        let view = by_name.remove(name).ok_or_else(|| {
            ProfileError::Parse(format!("{}: unknown view {name:?}", path.display()))
        })?;
        reordered.push(view);
    }
    *views = reordered;
    let text = toml::to_string_pretty(&root)
        .map_err(|e| ProfileError::Write(format!("{}: {e}", path.display())))?;
    std::fs::write(path, text).map_err(|e| ProfileError::Write(format!("{}: {e}", path.display())))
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
        if let Some(pane_layout) = &ui.pane_layout {
            profile.ui.pane_layout = pane_layout.clone();
        }
        if let Some(pane_width) = ui.pane_width {
            profile.ui.pane_width = pane_width;
        }
        for (column, template) in &ui.column_templates {
            profile
                .ui
                .column_templates
                .insert(column.clone(), template.clone());
        }
        if let Some(save_template) = &ui.save_template {
            profile.ui.save_template = save_template.clone();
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
    for rule in &layer.colors {
        let same = |existing: &ColorRule| {
            existing.column == rule.column && existing.op == rule.op && existing.value == rule.value
        };
        match profile.colors.iter_mut().find(|existing| same(existing)) {
            Some(existing) => *existing = rule.clone(),
            None => profile.colors.push(rule.clone()),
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
