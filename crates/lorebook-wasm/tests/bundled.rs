//! Host integration tests for the ten committed first-party WASM artifacts.

use lorebook_kernel::{
    CommandRegistry, CommandSpec, Context, CorePlugin, Kernel, KernelError, Plugin,
};
use lorebook_wasm::{Manifest, WasmPlugin};
use serde_json::{json, Value};
use std::sync::Arc;

struct FixturePlugin;

impl Plugin for FixturePlugin {
    fn name(&self) -> &'static str {
        "test.fixture"
    }

    fn dependencies(&self) -> &'static [&'static str] {
        &["commands"]
    }

    fn apply(&self, ctx: &Context) -> Result<(), KernelError> {
        let commands = ctx.require::<CommandRegistry>("commands")?;
        commands.register(CommandSpec::new("book.chapters", "fixture"), |_| {
            Ok(json!([{"html": "<p>one two</p>"}]))
        })?;
        commands.register(CommandSpec::new("column.set", "fixture"), |_| {
            Ok(json!({"ok": true}))
        })?;
        commands.register(CommandSpec::new("library.get", "fixture"), |invocation| {
            let id = invocation.args.get("id").cloned().unwrap_or(json!(1));
            Ok(json!({
                "id": id,
                "title": "Book",
                "authors": ["Author"],
                "hasCover": true,
                "languages": ["eng"],
                "formats": ["EPUB"],
                "identifiers": [{"scheme": "goodreads", "value": "1"}],
                "lastModified": "2026-12-05T00:00:00Z",
                "series": "Series",
                "seriesIndex": 1.0
            }))
        })?;
        commands.register(CommandSpec::new("book.update", "fixture"), |_| {
            Ok(json!({"id": 1}))
        })?;
        commands.register(CommandSpec::new("metadata.search", "fixture"), |_| {
            Ok(json!({"suggestions": [{"title": "Suggestion"}]}))
        })?;
        Ok(())
    }
}

const IDS: [&str; 10] = [
    "duplicate-audit",
    "count-pages",
    "quality-check",
    "extract-isbn",
    "reading-list",
    "clean-metadata",
    "author-book-count",
    "manage-series",
    "import-list",
    "reading-goal",
];

fn plugin(id: &str, state_path: Option<&std::path::Path>) -> WasmPlugin {
    let manifest_text = match id {
        "duplicate-audit" => include_str!("../../../plugins/bundled/duplicate-audit.toml"),
        "count-pages" => include_str!("../../../plugins/bundled/count-pages.toml"),
        "quality-check" => include_str!("../../../plugins/bundled/quality-check.toml"),
        "extract-isbn" => include_str!("../../../plugins/bundled/extract-isbn.toml"),
        "reading-list" => include_str!("../../../plugins/bundled/reading-list.toml"),
        "clean-metadata" => include_str!("../../../plugins/bundled/clean-metadata.toml"),
        "author-book-count" => include_str!("../../../plugins/bundled/author-book-count.toml"),
        "manage-series" => include_str!("../../../plugins/bundled/manage-series.toml"),
        "import-list" => include_str!("../../../plugins/bundled/import-list.toml"),
        "reading-goal" => include_str!("../../../plugins/bundled/reading-goal.toml"),
        other => panic!("unknown plugin {other}"),
    };
    let wasm = match id {
        "duplicate-audit" => {
            include_bytes!("../../../plugins/bundled/duplicate-audit.wasm") as &[u8]
        }
        "count-pages" => include_bytes!("../../../plugins/bundled/count-pages.wasm") as &[u8],
        "quality-check" => include_bytes!("../../../plugins/bundled/quality-check.wasm") as &[u8],
        "extract-isbn" => include_bytes!("../../../plugins/bundled/extract-isbn.wasm") as &[u8],
        "reading-list" => include_bytes!("../../../plugins/bundled/reading-list.wasm") as &[u8],
        "clean-metadata" => {
            include_bytes!("../../../plugins/bundled/clean-metadata.wasm") as &[u8]
        }
        "author-book-count" => {
            include_bytes!("../../../plugins/bundled/author-book-count.wasm") as &[u8]
        }
        "manage-series" => include_bytes!("../../../plugins/bundled/manage-series.wasm") as &[u8],
        "import-list" => include_bytes!("../../../plugins/bundled/import-list.wasm") as &[u8],
        "reading-goal" => include_bytes!("../../../plugins/bundled/reading-goal.wasm") as &[u8],
        other => panic!("unknown plugin {other}"),
    };
    let manifest: Manifest = toml::from_str(manifest_text).unwrap();
    let plugin = WasmPlugin::from_bytes(manifest, wasm.to_vec()).unwrap();
    match state_path {
        Some(path) => plugin.with_state_path(path),
        None => plugin,
    }
}

fn kernel_with(id: &str, state_path: Option<&std::path::Path>) -> (Kernel, Arc<CommandRegistry>) {
    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();
    kernel.load(Arc::new(FixturePlugin)).unwrap();
    kernel
        .load(Arc::new(plugin(id, state_path)) as Arc<dyn Plugin>)
        .unwrap();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    (kernel, commands)
}

fn invoke(commands: &CommandRegistry, name: &str, args: Value) -> Value {
    commands.invoke(name, args).unwrap()
}

#[test]
fn all_ten_bundled_plugins_load_and_register_their_namespace() {
    for id in IDS {
        let (kernel, commands) = kernel_with(id, None);
        assert!(kernel.is_active(&format!("lorebook.wasm.{id}")));
        assert!(
            commands
                .list()
                .iter()
                .any(|command| command.name.starts_with(&format!("{id}."))),
            "{id} registered no namespaced command"
        );
    }
}

#[test]
fn every_bundled_plugin_command_has_a_working_host_path() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state.json");

    let (_, commands) = kernel_with("duplicate-audit", None);
    assert_eq!(
        invoke(
            &commands,
            "duplicate-audit.scan",
            json!({"books": [
                {"id": 1, "title": "Dune", "authors": ["Frank Herbert"], "identifiers": []},
                {"id": 2, "title": " dune ", "authors": ["frank herbert"], "identifiers": []}
            ]})
        )["duplicate_groups"],
        json!(1)
    );

    let (_, commands) = kernel_with("count-pages", None);
    assert_eq!(
        invoke(&commands, "count-pages.estimate", json!({"book": 1}))["words"],
        json!(2)
    );

    let (_, commands) = kernel_with("quality-check", None);
    assert_eq!(
        invoke(&commands, "quality-check.book", json!({"book": 1}))["failed"],
        json!(1)
    );

    let (_, commands) = kernel_with("extract-isbn", None);
    assert_eq!(
        invoke(
            &commands,
            "extract-isbn.scan",
            json!({"book": 1, "apply": true})
        )["applied"],
        json!(false)
    );

    let (_, commands) = kernel_with("reading-list", Some(&state));
    invoke(
        &commands,
        "reading-list.add",
        json!({"list": "tbr", "book": 1}),
    );
    assert_eq!(
        invoke(&commands, "reading-list.list", json!({"list": "tbr"}))["books"][0]["title"],
        json!("Book")
    );
    invoke(
        &commands,
        "reading-list.move",
        json!({"list": "tbr", "book": 1, "position": 0}),
    );
    invoke(
        &commands,
        "reading-list.remove",
        json!({"list": "tbr", "book": 1}),
    );
    invoke(&commands, "reading-list.clear", json!({"list": "tbr"}));

    let (_, commands) = kernel_with("clean-metadata", None);
    assert_eq!(
        invoke(&commands, "clean-metadata.preview", json!({"book": 1}))["applied"],
        json!(false)
    );

    let (_, commands) = kernel_with("author-book-count", None);
    assert_eq!(
        invoke(
            &commands,
            "author-book-count.count",
            json!({"books": [{"id": 1, "authors": ["Author"]}]})
        )["authors"][0]["books"],
        json!(1)
    );

    let (_, commands) = kernel_with("manage-series", None);
    assert_eq!(
        invoke(
            &commands,
            "manage-series.audit",
            json!({"books": [{"id": 1, "series": "Series", "seriesIndex": 0}]})
        )["failed"],
        json!(1)
    );

    let (_, commands) = kernel_with("import-list", None);
    assert_eq!(
        invoke(
            &commands,
            "import-list.resolve",
            json!({"identifiers": ["9780441172719"]})
        )["results"][0]["suggestions"][0]["title"],
        json!("Suggestion")
    );

    let (_, commands) = kernel_with("reading-goal", Some(&state));
    invoke(
        &commands,
        "reading-goal.set",
        json!({"year": 2026, "target": 1}),
    );
    assert_eq!(
        invoke(
            &commands,
            "reading-goal.progress",
            json!({"year": 2026, "states": [{"posFrac": 1.0}]})
        )["finished"],
        json!(1)
    );
}

#[test]
fn a_removed_call_capability_is_denied_at_the_host_boundary() {
    let manifest: Manifest =
        toml::from_str(include_str!("../../../plugins/bundled/count-pages.toml")).unwrap();
    let mut denied = manifest.clone();
    denied
        .capabilities
        .retain(|capability| capability != "commands.call:book.chapters");
    let plugin = WasmPlugin::from_bytes(
        denied,
        (include_bytes!("../../../plugins/bundled/count-pages.wasm") as &[u8]).to_vec(),
    )
    .unwrap();
    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();
    kernel.load(Arc::new(FixturePlugin)).unwrap();
    kernel.load(Arc::new(plugin)).unwrap();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let error = commands
        .invoke("count-pages.estimate", json!({"book": 1}))
        .unwrap_err();
    assert!(error
        .to_string()
        .contains("plugin count-pages returned error"));
}
