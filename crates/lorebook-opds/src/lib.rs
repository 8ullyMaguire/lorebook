//! A read-only OPDS 1.x server.
//!
//! The server opens the library read-only and never writes: it is a view over
//! the same database the desktop app uses. Every request must present a device
//! key, either as HTTP Basic (device name + key) or as `?key=`.
//!
//! Only files inside the library root are served. A `reference` source that
//! points elsewhere is intentionally not exposed over HTTP; the managed import
//! is the safe default, and a server should not widen it silently.

use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use base64::Engine;
use lorebook_calibre::{list_books, search_books, Library};
use lorebook_core::Book;
use serde::Deserialize;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub name: String,
    pub key: String,
}

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub library: PathBuf,
    pub devices: Vec<Device>,
}

#[derive(Clone)]
struct AppState {
    library: PathBuf,
    devices: Arc<Vec<Device>>,
}

#[derive(Debug, Deserialize, Default)]
struct RequestParams {
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    page: Option<u32>,
    #[serde(default)]
    q: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    #[error("bind {0}: {1}")]
    Bind(String, std::io::Error),
    #[error("server: {0}")]
    Server(std::io::Error),
    #[error("library: {0}")]
    Library(#[from] lorebook_calibre::CalibreError),
}

/// Build the router. Separated from [`serve`] so tests can drive it with a
/// listener they own.
pub fn router(config: ServerConfig) -> Router {
    let state = AppState {
        library: config.library,
        devices: Arc::new(config.devices),
    };
    Router::new()
        .route("/opds", get(root))
        .route("/opds/", get(root))
        .route("/opds/all", get(all))
        .route("/opds/search", get(search))
        .route("/opds/books/{id}/download/{format}", get(download))
        .with_state(state)
}

/// Bind `addr` and serve until the future is dropped.
pub async fn serve(config: ServerConfig, addr: std::net::SocketAddr) -> Result<(), ServeError> {
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| ServeError::Bind(addr.to_string(), e))?;
    axum::serve(listener, router(config))
        .await
        .map_err(ServeError::Server)
}

fn authorized(state: &AppState, headers: &HeaderMap, params: &RequestParams) -> bool {
    if let Some(key) = &params.key {
        if state.devices.iter().any(|device| &device.key == key) {
            return true;
        }
    }
    let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let Some(encoded) = value.strip_prefix("Basic ") else {
        return false;
    };
    let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
        return false;
    };
    let Ok(pair) = String::from_utf8(decoded) else {
        return false;
    };
    let Some((name, key)) = pair.split_once(':') else {
        return false;
    };
    state
        .devices
        .iter()
        .any(|device| device.name == name && device.key == key)
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Basic realm=\"Lorebook\"")],
        "device key required",
    )
        .into_response()
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn now() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into())
}

fn feed_start(id: &str, title: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <feed xmlns=\"http://www.w3.org/2005/Atom\" \
               xmlns:opds=\"http://opds-spec.org/2010/catalog\" \
               xmlns:dc=\"http://purl.org/dc/terms/\">\n\
         <id>{id}</id>\n<title>{}</title>\n<updated>{}</updated>\n\
         <author><name>Lorebook</name></author>\n",
        xml_escape(title),
        now()
    )
}

fn navigation_feed(title: &str) -> String {
    let mut xml = feed_start("urn:lorebook:opds", title);
    xml.push_str(
        "<link rel=\"self\" href=\"/opds\" type=\"application/atom+xml;profile=opds-catalog;kind=navigation\"/>\n",
    );
    xml.push_str(
        "<entry><title>All books</title><id>urn:lorebook:opds:all</id>\
         <updated>1970-01-01T00:00:00Z</updated>\
         <content type=\"text\">Every book in this library</content>\
         <link rel=\"subsection\" href=\"/opds/all\" \
         type=\"application/atom+xml;profile=opds-catalog;kind=acquisition\"/></entry>\n",
    );
    xml.push_str(
        "<entry><title>Search</title><id>urn:lorebook:opds:search</id>\
         <updated>1970-01-01T00:00:00Z</updated>\
         <content type=\"text\">Search the catalogue</content>\
         <link rel=\"search\" href=\"/opds/search\" \
         type=\"application/atom+xml;profile=opds-catalog;kind=acquisition\"/></entry>\n",
    );
    xml.push_str("</feed>");
    xml
}

fn mime_for(format: &str) -> &'static str {
    match format.to_ascii_lowercase().as_str() {
        "epub" => "application/epub+zip",
        "pdf" => "application/pdf",
        "mobi" => "application/x-mobipocket-ebook",
        "azw3" => "application/vnd.amazon.ebook",
        "cbz" => "application/vnd.comicbook+zip",
        "cbr" => "application/vnd.comicbook-rar",
        "txt" => "text/plain; charset=utf-8",
        "djvu" => "image/vnd.djvu",
        _ => "application/octet-stream",
    }
}

fn acquisition_entry(book: &Book) -> String {
    let mut xml = format!(
        "<entry><title>{}</title><id>urn:lorebook:book:{}</id><updated>{}</updated>\n",
        xml_escape(&book.title),
        book.id,
        now()
    );
    for author in &book.authors {
        xml.push_str(&format!(
            "<author><name>{}</name></author>\n",
            xml_escape(author)
        ));
    }
    let summary = if book.authors.is_empty() {
        book.title.clone()
    } else {
        format!("{} — {}", book.title, book.authors.join(", "))
    };
    xml.push_str(&format!(
        "<content type=\"text\">{}</content>\n",
        xml_escape(&summary)
    ));
    for source in book.usable_formats() {
        xml.push_str(&format!(
            "<link rel=\"http://opds-spec.org/acquisition\" href=\"/opds/books/{}/download/{}\" type=\"{}\"/>\n",
            book.id,
            url_component(&source.format),
            mime_for(&source.format)
        ));
    }
    xml.push_str("</entry>\n");
    xml
}

fn url_component(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

fn acquisition_feed(id: &str, title: &str, books: &[Book], page: u32, total: usize) -> String {
    let mut xml = feed_start(id, title);
    xml.push_str(&format!(
        "<link rel=\"self\" href=\"{}\" type=\"application/atom+xml;profile=opds-catalog;kind=acquisition\"/>\n",
        xml_escape(id)
    ));
    let per_page = 50usize;
    if page > 1 {
        let previous = format!("?page={}", page - 1);
        xml.push_str(&format!(
            "<link rel=\"previous\" href=\"{}\" type=\"application/atom+xml;profile=opds-catalog;kind=acquisition\"/>\n",
            xml_escape(&previous)
        ));
    }
    if page as usize * per_page < total {
        let next = format!("?page={}", page + 1);
        xml.push_str(&format!(
            "<link rel=\"next\" href=\"{}\" type=\"application/atom+xml;profile=opds-catalog;kind=acquisition\"/>\n",
            xml_escape(&next)
        ));
    }
    for book in books {
        xml.push_str(&acquisition_entry(book));
    }
    xml.push_str("</feed>");
    xml
}

async fn root(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<RequestParams>,
) -> Response {
    if !authorized(&state, &headers, &params) {
        return unauthorized();
    }
    xml_response(navigation_feed("Lorebook"))
}

async fn all(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<RequestParams>,
) -> Response {
    if !authorized(&state, &headers, &params) {
        return unauthorized();
    }
    let page = params.page.unwrap_or(1).max(1);
    let library = state.library.clone();
    match tokio::task::spawn_blocking(move || -> Result<(Vec<Book>, usize), String> {
        let library = Library::open_read_only(&library).map_err(|e| e.to_string())?;
        let books = list_books(library.conn()).map_err(|e| e.to_string())?;
        let total = books.len();
        let start = ((page - 1) * 50) as usize;
        let page_books: Vec<Book> = books.into_iter().skip(start).take(50).collect();
        Ok((page_books, total))
    })
    .await
    {
        Ok(Ok((books, total))) => xml_response(acquisition_feed(
            "/opds/all",
            "All books",
            &books,
            page,
            total,
        )),
        Ok(Err(error)) => (StatusCode::INTERNAL_SERVER_ERROR, error).into_response(),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    }
}

async fn search(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<RequestParams>,
) -> Response {
    if !authorized(&state, &headers, &params) {
        return unauthorized();
    }
    let query = params.q.clone().unwrap_or_default();
    if query.trim().is_empty() {
        return (StatusCode::BAD_REQUEST, "q is required").into_response();
    }
    let page = params.page.unwrap_or(1).max(1);
    let library = state.library.clone();
    let expression = query.clone();
    match tokio::task::spawn_blocking(move || -> Result<(Vec<Book>, usize), String> {
        let library = Library::open_read_only(&library).map_err(|e| e.to_string())?;
        let result = search_books(library.conn(), &expression, 50, ((page - 1) * 50) as i64)
            .map_err(|e| e.to_string())?;
        Ok((result.books, result.total.max(0) as usize))
    })
    .await
    {
        Ok(Ok((books, total))) => xml_response(acquisition_feed(
            "/opds/search",
            "Search",
            &books,
            page,
            total,
        )),
        Ok(Err(error)) => (StatusCode::BAD_REQUEST, error).into_response(),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    }
}

async fn download(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, format)): Path<(i64, String)>,
    Query(params): Query<RequestParams>,
) -> Response {
    if !authorized(&state, &headers, &params) {
        return unauthorized();
    }
    let library = state.library.clone();
    let wanted = format.clone();
    match tokio::task::spawn_blocking(move || -> Result<Option<(PathBuf, Vec<u8>)>, String> {
        let opened = Library::open_read_only(&library).map_err(|e| e.to_string())?;
        let book = lorebook_calibre::get_book(opened.conn(), id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("book {id} does not exist"))?;
        let source = match book
            .usable_formats()
            .find(|source| source.format.eq_ignore_ascii_case(&wanted))
        {
            Some(source) => source,
            None => return Ok(None),
        };
        let candidate = if source.path.is_absolute() {
            source.path.clone()
        } else {
            library.join(&source.path)
        };
        let canonical = match candidate.canonicalize() {
            Ok(path) => path,
            Err(_) => return Ok(None),
        };
        let root = match library.canonicalize() {
            Ok(path) => path,
            Err(_) => return Ok(None),
        };
        if !canonical.starts_with(&root) {
            return Ok(None);
        }
        let bytes = std::fs::read(&canonical).map_err(|e| e.to_string())?;
        Ok(Some((canonical, bytes)))
    })
    .await
    {
        Ok(Ok(Some((path, bytes)))) => {
            let mime = mime_for(&format);
            let filename = path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| format!("book-{id}.{}", format.to_lowercase()));
            (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, mime.to_string()),
                    (
                        header::CONTENT_DISPOSITION,
                        format!("attachment; filename=\"{}\"", filename.replace('"', "")),
                    ),
                ],
                Body::from(bytes),
            )
                .into_response()
        }
        Ok(Ok(None)) => (StatusCode::NOT_FOUND, "no such format").into_response(),
        Ok(Err(error)) => (StatusCode::NOT_FOUND, error).into_response(),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    }
}

fn xml_response(body: String) -> Response {
    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            "application/atom+xml;profile=opds-catalog;kind=navigation",
        )],
        body,
    )
        .into_response()
}

/// Resolve a source path the same way the download handler does. Exposed for
/// tests and for callers that want to validate their library layout.
pub fn resolve_inside(root: &FsPath, source: &FsPath) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    let candidate = if source.is_absolute() {
        source.to_path_buf()
    } else {
        root.join(source)
    };
    let canonical = candidate.canonicalize().ok()?;
    canonical.starts_with(&root).then_some(canonical)
}
