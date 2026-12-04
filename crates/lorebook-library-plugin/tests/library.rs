//! Contract tests for the library plugin. The plugin must provide the same
//! operations the old `AppState` grew one Tauri command at a time, but through
//! the kernel: services for callers, commands for every action.

use lorebook_kernel::{CommandError, CommandRegistry, CorePlugin, Kernel};
use lorebook_library_plugin::LibraryPlugin;
use serde_json::json;
use std::sync::Arc;

fn kernel_with_library() -> Kernel {
    let kernel = Kernel::new();
    kernel.load(Arc::new(CorePlugin)).unwrap();
    kernel.load(Arc::new(LibraryPlugin)).unwrap();
    kernel
}

#[test]
fn the_library_plugin_registers_its_commands_and_service() {
    let kernel = kernel_with_library();

    assert!(kernel.is_active("lorebook.library"));
    assert!(kernel
        .service::<lorebook_library_plugin::LibraryService>("library")
        .is_some());

    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    for name in [
        "library.create",
        "library.open",
        "library.close",
        "library.path",
        "library.read_only",
        "library.list",
        "library.get",
    ] {
        assert!(commands.contains(name), "missing {name}");
    }
}

#[test]
fn create_list_get_and_close_work_through_commands() {
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Calibre Library");

    let created = commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .unwrap();
    assert_eq!(created, json!(0));

    let listed = commands
        .invoke("library.list", json!({"limit": 10, "offset": 0}))
        .unwrap();
    assert_eq!(listed["total"], json!(0));
    assert_eq!(listed["books"], json!([]));

    let current = commands.invoke("library.path", json!({})).unwrap();
    assert_eq!(current, json!(path.to_string_lossy()));

    assert_eq!(
        commands.invoke("library.close", json!({})).unwrap(),
        json!(null)
    );
    assert!(matches!(
        commands.invoke("library.list", json!({})),
        Err(CommandError::Handler(_))
    ));
}

#[test]
fn loading_the_library_plugin_without_the_core_leaves_it_inactive() {
    let kernel = Kernel::new();
    kernel.load(Arc::new(LibraryPlugin)).unwrap();

    assert!(!kernel.is_active("lorebook.library"));
    assert!(kernel
        .service::<lorebook_library_plugin::LibraryService>("library")
        .is_none());
}

#[test]
fn unloading_the_library_plugin_removes_its_commands() {
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();

    kernel.unload("lorebook.library").unwrap();

    assert!(!kernel.is_active("lorebook.library"));
    assert!(matches!(
        commands.invoke("library.path", json!({})),
        Err(CommandError::NotFound(_))
    ));
    assert!(kernel
        .service::<lorebook_library_plugin::LibraryService>("library")
        .is_none());
}

#[test]
fn a_library_can_be_reopened_read_only_and_says_so() {
    let kernel = kernel_with_library();
    let commands = kernel
        .require_service::<CommandRegistry>("commands")
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Calibre Library");

    commands
        .invoke("library.create", json!({"path": path.to_string_lossy()}))
        .unwrap();
    commands.invoke("library.close", json!({})).unwrap();

    let count = commands
        .invoke(
            "library.open",
            json!({"path": path.to_string_lossy(), "read_only": true}),
        )
        .expect("open read-only");
    assert_eq!(count, json!(0));
    assert_eq!(
        commands.invoke("library.read_only", json!({})).unwrap(),
        json!(true)
    );

    // Reads still work through the Calibre `meta` view.
    let listed = commands
        .invoke("library.list", json!({"limit": 10, "offset": 0}))
        .expect("list read-only");
    assert_eq!(listed["total"], json!(0));

    commands.invoke("library.close", json!({})).unwrap();
    commands
        .invoke("library.open", json!({"path": path.to_string_lossy()}))
        .unwrap();
    assert_eq!(
        commands.invoke("library.read_only", json!({})).unwrap(),
        json!(false)
    );
}
