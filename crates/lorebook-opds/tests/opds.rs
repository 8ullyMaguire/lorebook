use base64::Engine;
use lorebook_opds::{router, Device, ServerConfig};
use std::io::{Read, Write};
use std::net::TcpStream;
use tokio::net::TcpListener;

async fn spawn(library: &std::path::Path, devices: Vec<Device>) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(ServerConfig {
        library: library.to_path_buf(),
        devices,
    });
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    addr
}

fn request(
    addr: std::net::SocketAddr,
    path: &str,
    authorization: Option<&str>,
) -> (u16, String, Vec<u8>) {
    let mut stream = TcpStream::connect(addr).unwrap();
    let authorization = authorization
        .map(|value| format!("Authorization: {value}\r\n"))
        .unwrap_or_default();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n{authorization}\r\n"
    )
    .unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .unwrap();
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let body = raw[split + 4..].to_vec();
    let status = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    (status, head, body)
}

fn basic(name: &str, key: &str) -> String {
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("{name}:{key}"))
    )
}

fn library_with_one_book(dir: &std::path::Path) -> (std::path::PathBuf, i64) {
    let library = dir.join("Library");
    let conn = lorebook_calibre::create_library(&library).unwrap();
    drop(conn);
    let inbox = dir.join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::write(inbox.join("dune.epub"), b"pretend epub bytes").unwrap();
    let conn = lorebook_calibre::Library::open(&library).unwrap();
    let report = lorebook_scan::scan(
        conn.conn(),
        &lorebook_scan::ScanRoot {
            id: 0,
            path: inbox,
            recursive: false,
        },
        &lorebook_scan::ScanOptions::default(),
    )
    .unwrap();
    assert_eq!(report.added, 1);
    let book: i64 = conn
        .conn()
        .query_row("SELECT DISTINCT book FROM book_sources", [], |r| r.get(0))
        .unwrap();
    drop(conn);
    let conn = lorebook_calibre::Library::open(&library).unwrap();
    lorebook_scan::import_book(
        conn.conn(),
        book,
        &library,
        lorebook_scan::ImportMode::Managed,
    )
    .unwrap();
    (library, book)
}

#[tokio::test(flavor = "multi_thread")]
async fn opds_requires_a_device_key_and_serves_an_acquisition_feed() {
    let dir = tempfile::tempdir().unwrap();
    let (library, book) = library_with_one_book(dir.path());
    let addr = spawn(
        &library,
        vec![Device {
            name: "tester".into(),
            key: "secret".into(),
        }],
    )
    .await;

    let (status, headers, _) = request(addr, "/opds", None);
    assert_eq!(status, 401);
    assert!(headers.to_lowercase().contains("www-authenticate: basic"));

    let (status, _, body) = request(addr, "/opds", Some(&basic("tester", "secret")));
    assert_eq!(status, 200);
    let xml = String::from_utf8(body).unwrap();
    assert!(xml.contains("<title>Lorebook</title>"));
    assert!(xml.contains("/opds/all"));

    let (status, _, body) = request(addr, "/opds/all?key=secret", None);
    assert_eq!(status, 200);
    let xml = String::from_utf8(body).unwrap();
    assert!(xml.contains("<title>dune</title>"));
    assert!(xml.contains(&format!("/opds/books/{book}/download/")));
    assert!(xml.contains("application/epub+zip"));

    let (status, headers, body) = request(
        addr,
        &format!("/opds/books/{book}/download/EPUB?key=secret"),
        None,
    );
    assert_eq!(status, 200);
    assert!(headers
        .to_lowercase()
        .contains("content-type: application/epub+zip"));
    assert_eq!(body, b"pretend epub bytes");

    let (status, _, body) = request(addr, "/opds/search?q=title:dune&key=secret", None);
    assert_eq!(status, 200);
    assert!(String::from_utf8_lossy(&body).contains("<title>dune</title>"));

    let (status, _, _) = request(addr, "/opds/search?q=rating:nope&key=secret", None);
    assert_eq!(status, 400);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_key_is_unauthorized_and_an_unknown_format_is_404() {
    let dir = tempfile::tempdir().unwrap();
    let (library, book) = library_with_one_book(dir.path());
    let addr = spawn(
        &library,
        vec![Device {
            name: "tester".into(),
            key: "secret".into(),
        }],
    )
    .await;
    let (status, _, _) = request(addr, "/opds?key=wrong", None);
    assert_eq!(status, 401);
    let (status, _, _) = request(
        addr,
        &format!("/opds/books/{book}/download/PDF?key=secret"),
        None,
    );
    assert_eq!(status, 404);
}

#[test]
fn only_paths_inside_the_library_root_resolve() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Library");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("book.epub"), b"x").unwrap();
    let outside = dir.path().join("outside.epub");
    std::fs::write(&outside, b"x").unwrap();
    assert!(lorebook_opds::resolve_inside(&root, std::path::Path::new("book.epub")).is_some());
    assert!(lorebook_opds::resolve_inside(&root, &outside).is_none());
}
