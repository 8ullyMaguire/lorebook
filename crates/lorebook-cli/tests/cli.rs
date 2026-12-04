use std::process::Command;

fn lorebook() -> Command {
    Command::new(env!("CARGO_BIN_EXE_lorebook"))
}

#[test]
fn scan_query_import_and_export_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let library = dir.path().join("Library");
    let conn = lorebook_calibre::create_library(&library).unwrap();
    drop(conn);
    let inbox = dir.path().join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::write(inbox.join("alpha.epub"), b"not really an epub").unwrap();
    std::fs::write(inbox.join("beta.pdf"), b"%PDF-1.4\n").unwrap();

    let out = lorebook()
        .args([
            "--library",
            library.to_str().unwrap(),
            "scan",
            inbox.to_str().unwrap(),
            "--recursive",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["added"], 2);
    assert_eq!(report["errors"].as_array().unwrap().len(), 0);

    let out = lorebook()
        .args([
            "--library",
            library.to_str().unwrap(),
            "query",
            "alpha",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let page: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(page["total"], 1);
    assert!(page["books"][0]["title"]
        .as_str()
        .unwrap()
        .contains("alpha"));

    let out = lorebook()
        .args([
            "--library",
            library.to_str().unwrap(),
            "import",
            inbox.to_str().unwrap(),
            "--recursive",
            "--mode",
            "reference",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("imported 2 files"));

    let export = dir.path().join("books.json");
    let out = lorebook()
        .args([
            "--library",
            library.to_str().unwrap(),
            "export",
            "--out",
            export.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let books: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&export).unwrap()).unwrap();
    assert_eq!(books.as_array().unwrap().len(), 2);
}

#[test]
fn a_bad_search_is_a_failure_not_an_empty_page() {
    let dir = tempfile::tempdir().unwrap();
    let library = dir.path().join("Library");
    drop(lorebook_calibre::create_library(&library).unwrap());
    let out = lorebook()
        .args([
            "--library",
            library.to_str().unwrap(),
            "query",
            "rating:not-a-number",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("expected a number"));
}
