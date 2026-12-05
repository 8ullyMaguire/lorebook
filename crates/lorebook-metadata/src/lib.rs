//! Metadata providers as data.
//!
//! A provider is a `ProviderSpec` parsed from `providers.json`: endpoint,
//! capability flags, field paths and a cover template. Adding one is editing
//! data, not adding a match arm. JSON paths use `.` for objects and `.N` for
//! arrays; XML paths name elements by local name (`dc:title`), because SRU
//! providers speak Dublin Core. A template language here would be a second,
//! weaker one.

use roxmltree::{Document, Node};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub covers: bool,
    pub subjects: bool,
    pub language: bool,
    pub free_text: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldPaths {
    pub items: String,
    pub title: String,
    #[serde(default)]
    pub authors: Option<String>,
    #[serde(default)]
    pub year: Option<String>,
    #[serde(default)]
    pub isbn: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub subjects: Option<String>,
    #[serde(default)]
    pub cover_key: Option<String>,
    #[serde(default)]
    pub id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSpec {
    pub id: String,
    pub name: String,
    pub requires_key: bool,
    pub capabilities: Capabilities,
    /// Disabled providers stay in the registry with a reason: the menu is data,
    /// and a missing provider must be explainable rather than invisible.
    pub enabled: bool,
    #[serde(default)]
    pub reason: Option<String>,
    /// Wire format of the response: `json` (default) or `xml` (SRU/Dublin Core).
    #[serde(default = "default_format")]
    pub format: String,
    #[serde(default)]
    pub search_url: Option<String>,
    /// HTTP method for the request. GraphQL providers use POST.
    #[serde(default = "default_method")]
    pub method: String,
    /// Raw request body template. `{query}`, `{key}` and `{limit}` are
    /// substituted with JSON-escaped values, so a GraphQL variables object
    /// stays valid JSON.
    #[serde(default)]
    pub body: Option<String>,
    /// Request headers; values may contain `{key}` (sent raw, never URL-encoded).
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub cover_template: Option<String>,
    #[serde(default = "default_limit")]
    pub limit: usize,
    #[serde(default)]
    pub min_interval_ms: u64,
    #[serde(default)]
    pub fields: Option<FieldPaths>,
}

fn default_limit() -> usize {
    5
}

fn default_method() -> String {
    "GET".into()
}

fn default_format() -> String {
    "json".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub provider: String,
    pub id: Option<String>,
    pub title: String,
    pub authors: Vec<String>,
    pub year: Option<i32>,
    pub isbn: Option<String>,
    pub language: Option<String>,
    pub subjects: Vec<String>,
    pub cover_url: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum MetadataError {
    #[error("unknown provider {0}")]
    UnknownProvider(String),
    #[error("provider {0} is disabled: {1}")]
    Disabled(String, String),
    #[error("provider {0} needs an API key")]
    MissingKey(String),
    #[error("http: {0}")]
    Http(String),
    #[error("response: {0}")]
    Response(String),
}

pub struct Registry {
    specs: Vec<ProviderSpec>,
    last_call: Mutex<HashMap<String, Instant>>,
}

impl Registry {
    /// The built-in registry. It is a JSON document on purpose: a user-edited
    /// copy can replace it without a code change.
    pub fn builtin() -> Result<Self, MetadataError> {
        let text = include_str!("providers.json");
        Self::from_json(text)
    }

    pub fn from_json(text: &str) -> Result<Self, MetadataError> {
        let specs: Vec<ProviderSpec> =
            serde_json::from_str(text).map_err(|e| MetadataError::Response(e.to_string()))?;
        Ok(Self {
            specs,
            last_call: Mutex::new(HashMap::new()),
        })
    }

    pub fn specs(&self) -> &[ProviderSpec] {
        &self.specs
    }

    pub fn spec(&self, id: &str) -> Result<&ProviderSpec, MetadataError> {
        self.specs
            .iter()
            .find(|spec| spec.id == id)
            .ok_or_else(|| MetadataError::UnknownProvider(id.to_string()))
    }

    /// Search one provider. Rate limiting is per provider and in-process; the
    /// caller owns caching, because cache scope belongs to the library.
    pub fn search(
        &self,
        provider: &str,
        query: &str,
        api_key: Option<&str>,
    ) -> Result<Vec<Suggestion>, MetadataError> {
        let spec = self.spec(provider)?;
        if !spec.enabled {
            return Err(MetadataError::Disabled(
                spec.id.clone(),
                spec.reason
                    .clone()
                    .unwrap_or_else(|| "not implemented".into()),
            ));
        }
        if query.trim().is_empty() {
            return Ok(Vec::new());
        }
        if spec.requires_key && api_key.is_none_or(|key| key.trim().is_empty()) {
            return Err(MetadataError::MissingKey(spec.id.clone()));
        }
        self.throttle(spec);

        let template = spec
            .search_url
            .as_deref()
            .ok_or_else(|| MetadataError::Response("no search URL".into()))?;
        let key = api_key.unwrap_or("");
        let url = render(template, query, key, spec.limit);
        let mut request = ureq::request(&spec.method, &url)
            .set("User-Agent", "Lorebook/0.1 (metadata suggestions)")
            .timeout(Duration::from_secs(15));
        for (name, value) in &spec.headers {
            request = request.set(name, &render_raw(value, query, key, spec.limit));
        }
        let response = match &spec.body {
            Some(body) => request
                .send_string(&render_body(body, query, key, spec.limit))
                .map_err(|e| MetadataError::Http(e.to_string()))?,
            None => request
                .call()
                .map_err(|e| MetadataError::Http(e.to_string()))?,
        };
        let body = response
            .into_string()
            .map_err(|e| MetadataError::Response(e.to_string()))?;
        let suggestions = parse_body(spec, &body)?;
        Ok(suggestions.into_iter().take(spec.limit).collect())
    }

    fn throttle(&self, spec: &ProviderSpec) {
        if spec.min_interval_ms == 0 {
            return;
        }
        let mut last = self.last_call.lock().expect("rate limiter poisoned");
        let wait = last.get(&spec.id).and_then(|at| {
            let minimum = Duration::from_millis(spec.min_interval_ms);
            minimum.checked_sub(at.elapsed())
        });
        if let Some(wait) = wait {
            std::thread::sleep(wait);
        }
        last.insert(spec.id.clone(), Instant::now());
    }
}

fn render(template: &str, query: &str, key: &str, limit: usize) -> String {
    let query = query.trim();
    let encoded: String = query
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            b' ' => "+".into(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    template
        .replace("{query}", &encoded)
        .replace("{key}", key)
        .replace("{limit}", &limit.to_string())
}

/// Raw substitution for headers and other non-URL text.
fn render_raw(template: &str, query: &str, key: &str, limit: usize) -> String {
    template
        .replace("{query}", query.trim())
        .replace("{key}", key)
        .replace("{limit}", &limit.to_string())
}

/// Escape a value for insertion inside a JSON string, without the quotes.
fn json_escape(value: &str) -> String {
    let quoted = serde_json::to_string(value).expect("strings always serialize");
    quoted[1..quoted.len() - 1].to_string()
}

/// Body substitution keeps a GraphQL variables object valid JSON.
fn render_body(template: &str, query: &str, key: &str, limit: usize) -> String {
    template
        .replace("{query}", &json_escape(query.trim()))
        .replace("{key}", &json_escape(key))
        .replace("{limit}", &limit.to_string())
}

/// Dispatch on the provider's wire format.
pub fn parse_body(spec: &ProviderSpec, body: &str) -> Result<Vec<Suggestion>, MetadataError> {
    if spec.format.eq_ignore_ascii_case("xml") {
        parse_xml_response(spec, body)
    } else {
        let value: serde_json::Value =
            serde_json::from_str(body).map_err(|e| MetadataError::Response(e.to_string()))?;
        parse_response(spec, &value)
    }
}

fn parse_xml_response(spec: &ProviderSpec, body: &str) -> Result<Vec<Suggestion>, MetadataError> {
    let fields = spec
        .fields
        .as_ref()
        .ok_or_else(|| MetadataError::Response("no field mapping".into()))?;
    let document =
        Document::parse(body).map_err(|e| MetadataError::Response(format!("xml: {e}")))?;
    let item_name = local_name(&fields.items);
    let mut out = Vec::new();
    for record in document
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == item_name)
    {
        let Some(raw_title) = xml_first(record, &fields.title) else {
            continue;
        };
        let authors: Vec<String> = fields
            .authors
            .as_deref()
            .map(|path| {
                xml_values(record, path)
                    .into_iter()
                    .map(|author| clean_author(&author))
                    .filter(|author| !author.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let title = clean_title(&raw_title, &authors);
        if title.is_empty() {
            continue;
        }
        let year = fields
            .year
            .as_deref()
            .and_then(|path| xml_first(record, path))
            .and_then(|text| first_year(&text));
        let isbn = fields.isbn.as_deref().and_then(|path| {
            let candidates: Vec<String> = xml_values(record, path)
                .into_iter()
                .filter_map(|value| normalise_isbn(&value))
                .collect();
            candidates
                .iter()
                .find(|isbn| {
                    isbn.len() == 13 && (isbn.starts_with("978") || isbn.starts_with("979"))
                })
                .or_else(|| candidates.first())
                .cloned()
        });
        let language = fields
            .language
            .as_deref()
            .and_then(|path| xml_first(record, path));
        let subjects = fields
            .subjects
            .as_deref()
            .map(|path| xml_values(record, path))
            .unwrap_or_default();
        let id = fields
            .id
            .as_deref()
            .and_then(|path| xml_first(record, path));
        let cover_url = match (&spec.cover_template, fields.cover_key.as_deref()) {
            (Some(template), Some(key)) => {
                xml_first(record, key).map(|value| template.replace("{value}", &value))
            }
            _ => None,
        };
        out.push(Suggestion {
            provider: spec.id.clone(),
            id,
            title,
            authors,
            year,
            isbn,
            language,
            subjects,
            cover_url,
        });
    }
    Ok(out)
}

fn local_name(path: &str) -> &str {
    path.rsplit(':').next().unwrap_or(path)
}

fn xml_values(node: Node<'_, '_>, path: &str) -> Vec<String> {
    let name = local_name(path);
    node.descendants()
        .filter(|child| child.is_element() && child.tag_name().name() == name)
        .filter_map(|child| child.text())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
        .collect()
}

fn xml_first(node: Node<'_, '_>, path: &str) -> Option<String> {
    xml_values(node, path).into_iter().next()
}

fn clean_author(author: &str) -> String {
    author
        .split(" [")
        .next()
        .unwrap_or(author)
        .split(" (")
        .next()
        .unwrap_or(author)
        .trim()
        .to_string()
}

fn clean_title(title: &str, authors: &[String]) -> String {
    let title = title.trim();
    if authors.is_empty() {
        return title.to_string();
    }
    match title.rfind(" / ") {
        Some(index) if index > 0 => title[..index].trim().to_string(),
        _ => title.to_string(),
    }
}

fn first_year(text: &str) -> Option<i32> {
    text.split(|c: char| !c.is_ascii_digit())
        .filter(|part| part.len() == 4)
        .find_map(|part| part.parse::<i32>().ok())
        .filter(|year| (1000..=2999).contains(year))
}

fn normalise_isbn(raw: &str) -> Option<String> {
    let mut text = raw.trim();
    let lower = text.to_ascii_lowercase();
    for prefix in ["urn:isbn:", "isbn:", "isbn "] {
        if lower.starts_with(prefix) {
            text = &text[prefix.len()..];
            break;
        }
    }
    let token = text.split_whitespace().next()?;
    let cleaned: String = token
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == 'X' || *c == 'x')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let valid_length = cleaned.len() == 13 || cleaned.len() == 10;
    if valid_length && cleaned.chars().any(|c| c.is_ascii_digit()) {
        Some(cleaned)
    } else {
        None
    }
}

/// Read a dot path out of a JSON value. An array reached by the path is
/// flattened, so `author_name` and `authors` both become lists.
pub fn values_at<'a>(value: &'a serde_json::Value, path: &str) -> Vec<&'a serde_json::Value> {
    let mut current = vec![value];
    for segment in path.split('.').filter(|part| !part.is_empty()) {
        let mut next = Vec::new();
        for value in current {
            match value {
                serde_json::Value::Object(map) => {
                    if let Some(found) = map.get(segment) {
                        next.push(found);
                    }
                }
                serde_json::Value::Array(items) => {
                    if let Ok(index) = segment.parse::<usize>() {
                        if let Some(found) = items.get(index) {
                            next.push(found);
                        }
                    } else {
                        for item in items {
                            if let serde_json::Value::Object(map) = item {
                                if let Some(found) = map.get(segment) {
                                    next.push(found);
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        current = next;
    }
    let mut out = Vec::new();
    for value in current {
        match value {
            serde_json::Value::Array(items) => out.extend(items.iter()),
            _ => out.push(value),
        }
    }
    out
}

fn text_at(value: &serde_json::Value, path: &str) -> Option<String> {
    values_at(value, path)
        .into_iter()
        .find_map(|value| match value {
            serde_json::Value::String(text) => Some(text.clone()),
            serde_json::Value::Number(number) => Some(number.to_string()),
            _ => None,
        })
}

fn texts_at(value: &serde_json::Value, path: &str) -> Vec<String> {
    values_at(value, path)
        .into_iter()
        .filter_map(|value| match value {
            serde_json::Value::String(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// Turn one provider body into suggestions. Public so a fixture can prove the
/// mapping without a network call.
pub fn parse_response(
    spec: &ProviderSpec,
    body: &serde_json::Value,
) -> Result<Vec<Suggestion>, MetadataError> {
    let fields = spec
        .fields
        .as_ref()
        .ok_or_else(|| MetadataError::Response("no field mapping".into()))?;
    let mut out = Vec::new();
    for item in values_at(body, &fields.items) {
        let Some(title) = text_at(item, &fields.title).filter(|t| !t.trim().is_empty()) else {
            continue;
        };
        let authors = fields
            .authors
            .as_deref()
            .map(|path| texts_at(item, path))
            .unwrap_or_default();
        let year = fields
            .year
            .as_deref()
            .and_then(|path| text_at(item, path))
            .and_then(|text| {
                text.get(0..4)
                    .and_then(|head| head.parse::<i32>().ok())
                    .or_else(|| text.parse::<i32>().ok())
            });
        let isbn = fields.isbn.as_deref().and_then(|path| text_at(item, path));
        let language = fields
            .language
            .as_deref()
            .and_then(|path| text_at(item, path));
        let subjects = fields
            .subjects
            .as_deref()
            .map(|path| texts_at(item, path))
            .unwrap_or_default();
        let id = fields.id.as_deref().and_then(|path| text_at(item, path));
        let cover_url = match (&spec.cover_template, fields.cover_key.as_deref()) {
            (Some(template), Some(key)) => {
                text_at(item, key).map(|value| template.replace("{value}", &value))
            }
            _ => None,
        };
        out.push(Suggestion {
            provider: spec.id.clone(),
            id,
            title,
            authors,
            year,
            isbn,
            language,
            subjects,
            cover_url,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> Registry {
        Registry::builtin().expect("builtin registry")
    }

    #[test]
    fn the_registry_lists_six_providers_as_data() {
        let registry = registry();
        let ids: Vec<&str> = registry
            .specs()
            .iter()
            .map(|spec| spec.id.as_str())
            .collect();
        assert_eq!(
            ids,
            vec![
                "openlibrary",
                "googlebooks",
                "hardcover",
                "dnb",
                "k10plus",
                "loc"
            ]
        );
        let disabled: Vec<&str> = registry
            .specs()
            .iter()
            .filter(|spec| !spec.enabled)
            .map(|spec| spec.id.as_str())
            .collect();
        assert_eq!(disabled, Vec::<&str>::new());
        for spec in registry.specs() {
            if !spec.enabled {
                assert!(spec.reason.is_some(), "{} needs a reason", spec.id);
            }
        }
    }

    #[test]
    fn open_library_json_maps_title_authors_year_isbn_and_cover() {
        let registry = registry();
        let spec = registry.spec("openlibrary").unwrap();
        let body = serde_json::json!({
            "docs": [{
                "key": "/works/OL1W",
                "title": "A Book",
                "author_name": ["Ada", "Grace"],
                "first_publish_year": 2020,
                "isbn": ["9780000000001"],
                "cover_i": 42,
                "language": ["eng"],
                "subject": ["computing"]
            }]
        });
        let suggestions = parse_response(spec, &body).unwrap();
        assert_eq!(suggestions.len(), 1);
        let s = &suggestions[0];
        assert_eq!(s.title, "A Book");
        assert_eq!(s.authors, vec!["Ada", "Grace"]);
        assert_eq!(s.year, Some(2020));
        assert_eq!(s.isbn.as_deref(), Some("9780000000001"));
        assert_eq!(s.language.as_deref(), Some("eng"));
        assert_eq!(s.subjects, vec!["computing"]);
        assert!(s.cover_url.as_deref().unwrap().contains("42"));
    }

    #[test]
    fn google_books_nested_paths_map_the_same_fields() {
        let registry = registry();
        let spec = registry.spec("googlebooks").unwrap();
        let body = serde_json::json!({
            "items": [{
                "id": "vol1",
                "volumeInfo": {
                    "title": "Another Book",
                    "authors": ["Ada"],
                    "publishedDate": "2019-05-01",
                    "industryIdentifiers": [{"type": "ISBN_13", "identifier": "9781"}],
                    "imageLinks": {"thumbnail": "https://example.test/c.jpg"},
                    "categories": ["Fiction"],
                    "language": "en"
                }
            }]
        });
        let suggestions = parse_response(spec, &body).unwrap();
        let s = &suggestions[0];
        assert_eq!(s.title, "Another Book");
        assert_eq!(s.year, Some(2019));
        assert_eq!(s.isbn.as_deref(), Some("9781"));
        assert_eq!(s.cover_url.as_deref(), Some("https://example.test/c.jpg"));
        assert_eq!(s.language.as_deref(), Some("en"));
    }

    #[test]
    fn a_missing_title_is_skipped_not_guessed() {
        let registry = registry();
        let spec = registry.spec("openlibrary").unwrap();
        let body = serde_json::json!({"docs": [{"author_name": ["Ada"]}]});
        assert!(parse_response(spec, &body).unwrap().is_empty());
    }

    #[test]
    fn hardcover_config_maps_graphql_search_hits() {
        let registry = registry();
        let spec = registry.spec("hardcover").unwrap();
        assert!(spec.enabled);
        assert_eq!(spec.method, "POST");
        assert!(spec.body.is_some());
        assert_eq!(
            spec.headers.get("Authorization").map(String::as_str),
            Some("Bearer {key}")
        );
        let body = serde_json::json!({
            "data": {"search": {"results": {"hits": [{
                "document": {
                    "id": 7,
                    "title": "Dune",
                    "author_names": ["Frank Herbert"],
                    "release_year": 1965,
                    "isbns": ["9780441013593"],
                    "image": {"url": "https://example.test/dune.jpg"},
                    "genres": ["Science fiction"]
                }
            }]}}}
        });
        let suggestions = parse_response(spec, &body).unwrap();
        assert_eq!(suggestions.len(), 1);
        assert_eq!(suggestions[0].title, "Dune");
        assert_eq!(suggestions[0].authors, vec!["Frank Herbert"]);
        assert_eq!(suggestions[0].year, Some(1965));
        assert_eq!(suggestions[0].isbn.as_deref(), Some("9780441013593"));
        assert_eq!(suggestions[0].subjects, vec!["Science fiction"]);
        assert_eq!(
            suggestions[0].cover_url.as_deref(),
            Some("https://example.test/dune.jpg")
        );
    }

    #[test]
    fn hardcover_without_a_key_is_refused_before_http() {
        let registry = registry();
        let error = registry.search("hardcover", "dune", None).unwrap_err();
        assert!(matches!(error, MetadataError::MissingKey(_)));
    }

    #[test]
    fn asking_a_disabled_provider_says_why() {
        let spec = serde_json::json!([{
            "id": "fixture-off",
            "name": "Fixture Off",
            "requiresKey": false,
            "capabilities": {"covers": false, "subjects": false, "language": false, "freeText": true},
            "enabled": false,
            "reason": "fixture serves SRU/XML",
            "searchUrl": "https://example.test/",
            "fields": {"items": "records", "title": "title"}
        }]);
        let registry = Registry::from_json(&serde_json::to_string(&spec).unwrap()).unwrap();
        let error = registry.search("fixture-off", "test", None).unwrap_err();
        assert!(matches!(error, MetadataError::Disabled(_, _)));
        assert!(error.to_string().contains("SRU"));
    }

    #[test]
    fn google_books_without_a_key_is_refused_before_http() {
        let registry = registry();
        let error = registry.search("googlebooks", "test", None).unwrap_err();
        assert!(matches!(error, MetadataError::MissingKey(_)));
    }

    #[test]
    #[ignore = "network: run explicitly to check a live provider"]
    fn live_open_library_returns_suggestions() {
        let registry = registry();
        let suggestions = registry.search("openlibrary", "dune", None).unwrap();
        assert!(!suggestions.is_empty());
        assert!(suggestions.iter().any(|s| s.title.contains("Dune")));
    }

    #[test]
    fn a_graphql_provider_posts_the_query_and_maps_search_hits() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 8192];
            loop {
                let n = stream.read(&mut buffer).unwrap();
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..n]);
                let text = String::from_utf8_lossy(&request);
                if let Some(head_end) = text.find("\r\n\r\n") {
                    let length = text[..head_end]
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|value| value.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if request.len() >= head_end + 4 + length {
                        break;
                    }
                }
            }
            let request = String::from_utf8_lossy(&request).into_owned();
            let body = r#"{"data":{"search":{"results":{"hits":[{"document":{"id":7,"title":"Dune","author_names":["Frank Herbert"],"release_year":1965,"isbns":["9780441013593"],"image":{"url":"https://example.test/dune.jpg"},"genres":["Science fiction"]}}]}}}}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).unwrap();
            request
        });
        let body_template = r#"{"query":"query Search($query: String!, $perPage: Int!) { search(query: $query, query_type: \"Book\", per_page: $perPage) { results } }","variables":{"query":"{query}","perPage":{limit}}}"#;
        let spec = serde_json::json!([{
            "id": "fixture-graphql",
            "name": "Fixture GraphQL",
            "requiresKey": true,
            "capabilities": {"covers": true, "subjects": true, "language": false, "freeText": true},
            "enabled": true,
            "method": "POST",
            "searchUrl": format!("http://127.0.0.1:{port}/v1/graphql"),
            "body": body_template,
            "headers": {"Authorization": "Bearer {key}"},
            "limit": 5,
            "fields": {
                "items": "data.search.results.hits",
                "title": "document.title",
                "authors": "document.author_names",
                "year": "document.release_year",
                "isbn": "document.isbns.0",
                "subjects": "document.genres",
                "coverKey": "document.image.url",
                "id": "document.id"
            },
            "coverTemplate": "{value}"
        }]);
        let registry = Registry::from_json(&serde_json::to_string(&spec).unwrap()).unwrap();
        let suggestions = registry
            .search("fixture-graphql", "dune", Some("test-key"))
            .unwrap();
        assert_eq!(suggestions.len(), 1);
        assert_eq!(suggestions[0].title, "Dune");
        assert_eq!(suggestions[0].authors, vec!["Frank Herbert"]);
        assert_eq!(suggestions[0].year, Some(1965));
        assert_eq!(suggestions[0].isbn.as_deref(), Some("9780441013593"));
        assert_eq!(
            suggestions[0].cover_url.as_deref(),
            Some("https://example.test/dune.jpg")
        );
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /v1/graphql "), "{request}");
        assert!(
            request
                .to_lowercase()
                .contains("authorization: bearer test-key"),
            "{request}"
        );
        assert!(
            request.contains("dune"),
            "query missing from body: {request}"
        );
    }

    #[test]
    fn query_encoding_handles_spaces_and_unicode() {
        assert_eq!(render("q={query}", "a b", "", 5), "q=a+b");
        assert_eq!(render("q={query}", "é", "", 5), "q=%C3%A9");
    }

    #[test]
    fn an_xml_provider_parses_dublin_core_records() {
        let spec = serde_json::json!([{
            "id": "fixture-xml",
            "name": "Fixture XML",
            "requiresKey": false,
            "capabilities": {"covers": false, "subjects": true, "language": true, "freeText": true},
            "enabled": true,
            "format": "xml",
            "searchUrl": "https://example.test/?q={query}",
            "fields": {
                "items": "record",
                "title": "dc:title",
                "authors": "dc:creator",
                "year": "dc:date",
                "isbn": "dc:identifier",
                "language": "dc:language",
                "subjects": "dc:subject"
            }
        }]);
        let registry = Registry::from_json(&serde_json::to_string(&spec).unwrap()).unwrap();
        let body = r#"<?xml version="1.0"?>
<searchRetrieveResponse xmlns="http://www.loc.gov/zing/srw/"><records><record><recordData>
<dc xmlns:dc="http://purl.org/dc/elements/1.1/">
  <dc:title>Dune / Frank Herbert</dc:title>
  <dc:creator>Herbert, Frank [Verfasser]</dc:creator>
  <dc:date>1965</dc:date>
  <dc:language>eng</dc:language>
  <dc:identifier>978-0-441-01359-3 : EUR 9.99</dc:identifier>
  <dc:identifier>0-441-01359-3</dc:identifier>
  <dc:subject>Science fiction</dc:subject>
</dc></recordData></record></records></searchRetrieveResponse>"#;
        let suggestions = parse_body(registry.spec("fixture-xml").unwrap(), body).unwrap();
        assert_eq!(suggestions.len(), 1);
        let suggestion = &suggestions[0];
        assert_eq!(suggestion.title, "Dune");
        assert_eq!(suggestion.authors, vec!["Herbert, Frank"]);
        assert_eq!(suggestion.year, Some(1965));
        assert_eq!(suggestion.isbn.as_deref(), Some("9780441013593"));
        assert_eq!(suggestion.language.as_deref(), Some("eng"));
        assert_eq!(suggestion.subjects, vec!["Science fiction"]);
    }

    #[test]
    #[ignore = "network: run explicitly to check the live SRU providers"]
    fn live_sru_providers_return_suggestions() {
        let registry = registry();
        for provider in ["dnb", "k10plus"] {
            let suggestions = registry.search(provider, "dune", None).unwrap();
            assert!(!suggestions.is_empty(), "{provider} returned nothing");
            println!(
                "{provider}: {} suggestions, first: {}",
                suggestions.len(),
                suggestions[0].title
            );
        }
    }

    #[test]
    fn the_sru_providers_are_enabled_with_xml_paths() {
        let registry = registry();
        let dnb = registry.spec("dnb").unwrap();
        assert!(dnb.enabled);
        assert_eq!(dnb.format, "xml");
        assert!(dnb
            .search_url
            .as_deref()
            .unwrap()
            .contains("recordSchema=oai_dc"));
        let k10plus = registry.spec("k10plus").unwrap();
        assert!(k10plus.enabled);
        assert_eq!(k10plus.format, "xml");
        assert!(k10plus
            .search_url
            .as_deref()
            .unwrap()
            .contains("recordSchema=dc"));
    }
}
