use lorebook_profile::{export, load, load_for, Profile};
use std::fs;

fn write(path: &std::path::Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn later_layers_override_scalars_merge_keys_and_views_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let global = dir.path().join("profile.toml");
    let library = dir.path().join("Library");
    write(
        &global,
        r#"
[ui]
theme = "dark"
density = "compact"
paneLayout = "left"
paneWidth = 420

[keys]
"j" = "book.next"
"k" = "book.prev"

[[views]]
name = "Reading"
query = "tag:reading"
columns = ["title", "authors"]
sort = "title"

[[views]]
name = "Unread"
query = "tag:unread"
"#,
    );
    write(
        &library.join(".lorebook/profile.toml"),
        r#"
[ui]
theme = "light"

[keys]
"g g" = "book.first"

[[views]]
name = "Reading"
query = "tag:reading and rating:>=7"
columns = ["title"]
"#,
    );

    let profile = load(&global, &lorebook_profile::library_profile_path(&library)).unwrap();
    assert_eq!(profile.ui.theme, "light");
    assert_eq!(profile.ui.density, "compact");
    assert_eq!(profile.ui.pane_layout, "left");
    assert_eq!(profile.ui.pane_width, 420);
    assert_eq!(profile.keys.get("j").unwrap(), "book.next");
    assert_eq!(profile.keys.get("g g").unwrap(), "book.first");
    assert_eq!(profile.views.len(), 2);
    let reading = profile.views.iter().find(|v| v.name == "Reading").unwrap();
    assert_eq!(reading.query, "tag:reading and rating:>=7");
    assert_eq!(reading.columns, vec!["title"]);
    let unread = profile.views.iter().find(|v| v.name == "Unread").unwrap();
    assert_eq!(unread.query, "tag:unread");
}

#[test]
fn built_in_column_templates_are_profile_data() {
    let dir = tempfile::tempdir().unwrap();
    let library = dir.path().join("Library");
    write(
        &library.join(".lorebook/profile.toml"),
        r#"
[ui]
theme = "nord"
saveTemplate = "{series}/{title}"

[ui.columnTemplates]
title = "{title:uppercase()}"
authors = "{authors:replace(\" \", \"_\")}"
"#,
    );
    let profile = load(
        &dir.path().join("missing.toml"),
        &lorebook_profile::library_profile_path(&library),
    )
    .unwrap();
    assert_eq!(
        profile.ui.column_templates.get("title").unwrap(),
        "{title:uppercase()}"
    );
    assert_eq!(profile.ui.column_templates.len(), 2);
    assert_eq!(profile.ui.save_template, "{series}/{title}");
}

#[test]
fn a_library_profile_works_without_a_global_one() {
    let dir = tempfile::tempdir().unwrap();
    let library = dir.path().join("Library");
    write(
        &library.join(".lorebook/profile.toml"),
        "[ui]\ntheme = \"sepia\"\n",
    );
    let profile = load(
        &dir.path().join("missing.toml"),
        &lorebook_profile::library_profile_path(&library),
    )
    .unwrap();
    assert_eq!(profile.ui.theme, "sepia");
    assert_eq!(profile.ui.density, "comfortable");
    assert_eq!(profile.ui.pane_layout, "right");
    assert_eq!(profile.ui.pane_width, 352);
}

#[test]
fn a_typo_in_toml_is_an_error_naming_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let global = dir.path().join("profile.toml");
    fs::write(&global, "[ui\ntheme = ").unwrap();
    let err = load(
        &global,
        &dir.path().join("Library").join(".lorebook/profile.toml"),
    )
    .unwrap_err();
    assert!(err.to_string().contains("profile.toml"));
    assert!(err.to_string().contains("parse profile"));
}

#[test]
fn an_exported_profile_reloads_identically() {
    let dir = tempfile::tempdir().unwrap();
    let original = Profile {
        ui: lorebook_profile::Ui {
            theme: "nord".into(),
            density: "dense".into(),
            pane_layout: "hidden".into(),
            pane_width: 300,
            column_templates: Default::default(),
            save_template: "{authors}/{title}".into(),
            extra: Default::default(),
        },
        keys: [("gg".to_string(), "book.first".to_string())].into(),
        views: vec![lorebook_profile::View {
            name: "Mine".into(),
            query: "author:me".into(),
            columns: vec!["title".into()],
            sort: Some("title".into()),
            group_by: None,
            extra: Default::default(),
        }],
        colors: lorebook_profile::default_colors(),
        extra: Default::default(),
    };
    let path = dir.path().join("out/profile.toml");
    export(&original, &path).unwrap();
    let reloaded = load(
        &path,
        &dir.path().join("Library").join(".lorebook/profile.toml"),
    )
    .unwrap();
    assert_eq!(reloaded, original);
}

#[test]
fn load_for_uses_the_library_relative_path() {
    let dir = tempfile::tempdir().unwrap();
    let library = dir.path().join("Library");
    fs::create_dir_all(&library).unwrap();
    assert_eq!(
        lorebook_profile::library_profile_path(&library),
        library.join(".lorebook/profile.toml")
    );
    // A missing global file must not stop a library open.
    assert!(load_for(&library).is_ok());
}

#[test]
fn colour_rules_ship_reading_status_defaults_and_merge_by_value() {
    let dir = tempfile::tempdir().unwrap();
    let global = dir.path().join("profile.toml");
    write(
        &global,
        r##"
[[colors]]
column = "reading_status"
value = "Read"
color = "#00ff00"

[[colors]]
column = "rating"
op = "gte"
value = "7"
color = "#98c379"
"##,
    );
    let profile = load(&global, &dir.path().join("Library/.lorebook/profile.toml")).unwrap();
    assert_eq!(profile.colors.len(), 6);
    let read = profile
        .colors
        .iter()
        .find(|rule| rule.column == "reading_status" && rule.value == "Read")
        .unwrap();
    assert_eq!(read.color, "#00ff00");
    let unread = profile
        .colors
        .iter()
        .find(|rule| rule.column == "reading_status" && rule.value == "Unread")
        .unwrap();
    assert_eq!(unread.color, "#abb2bf");
    assert!(read.matches("Read"));
    assert!(!read.matches("Currently Reading"));
    let rating = lorebook_profile::ColorRule {
        column: "rating".into(),
        op: lorebook_profile::ColorOp::Gte,
        value: "7".into(),
        color: "#fff".into(),
    };
    assert!(rating.matches("9"));
    assert!(!rating.matches("6"));
    let contains = lorebook_profile::ColorRule {
        column: "tags".into(),
        op: lorebook_profile::ColorOp::Contains,
        value: "fanfic".into(),
        color: "#fff".into(),
    };
    assert!(contains.matches("FanFic.Favorites"));
}

#[test]
fn saving_a_view_preserves_the_other_sections_and_upserts_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Library/.lorebook/profile.toml");
    write(
        &path,
        r##"
[ui]
theme = "sepia"

[keys]
"j" = "book.next"
"##,
    );
    let view = lorebook_profile::View {
        name: "Reading".into(),
        query: "tag:reading".into(),
        columns: vec!["title".into(), "authors".into()],
        sort: Some("title".into()),
        group_by: None,
        extra: Default::default(),
    };
    lorebook_profile::save_view(&path, &view).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("theme = \"sepia\""));
    let profile = load(&path, &dir.path().join("absent.toml")).unwrap();
    assert_eq!(profile.ui.theme, "sepia");
    assert_eq!(profile.keys.get("j").map(String::as_str), Some("book.next"));
    assert_eq!(profile.views.len(), 1);
    assert_eq!(profile.views[0].columns, vec!["title", "authors"]);

    let changed = lorebook_profile::View {
        query: "tag:reading and rating:>=8".into(),
        columns: vec!["title".into()],
        sort: Some("-title".into()),
        group_by: Some("authors".into()),
        ..view
    };
    lorebook_profile::save_view(&path, &changed).unwrap();
    let raw: toml::Value = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(raw["views"].as_array().unwrap().len(), 1);
    let profile = load(&path, &dir.path().join("absent.toml")).unwrap();
    assert_eq!(profile.views.len(), 1);
    assert_eq!(profile.views[0].query, "tag:reading and rating:>=8");
    assert_eq!(profile.views[0].group_by.as_deref(), Some("authors"));
}

#[test]
fn views_can_be_reordered_without_touching_other_sections() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Library/.lorebook/profile.toml");
    write(
        &path,
        r#"
[ui]
theme = "nord"

[[views]]
name = "A"
query = "tag:a"

[[views]]
name = "B"
query = "tag:b"

[[views]]
name = "C"
query = "tag:c"
"#,
    );
    lorebook_profile::reorder_views(&path, &["C".into(), "A".into(), "B".into()]).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    let root: toml::Value = toml::from_str(&text).unwrap();
    let names: Vec<&str> = root["views"]
        .as_array()
        .unwrap()
        .iter()
        .map(|view| view["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["C", "A", "B"]);
    assert_eq!(root["ui"]["theme"].as_str(), Some("nord"));

    let before = fs::read_to_string(&path).unwrap();
    assert!(
        lorebook_profile::reorder_views(&path, &["C".into(), "missing".into(), "A".into()])
            .is_err()
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
}
