//! Pure logic for the bundled Lorebook plugins.
//!
//! The modules are ordinary Rust so they can be tested on the host. The ten
//! `src/bin` targets only add the WASM export macro.

pub mod author_book_count;
pub mod clean_metadata;
pub mod count_pages;
pub mod duplicate_audit;
pub mod extract_isbn;
pub mod import_list;
pub mod manage_series;
pub mod quality_check;
pub mod reading_goal;
pub mod reading_list;

use serde_json::Value;

/// Remove tags and decode the small entity set EPUB chapter HTML needs.
pub fn text_from_html(html: &str) -> String {
    let mut text = String::with_capacity(html.len());
    let mut in_tag = false;
    for character in html.chars() {
        match character {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => text.push(character),
            _ => {}
        }
    }
    text.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
}

pub fn word_count(text: &str) -> usize {
    text.split_whitespace()
        .filter(|word| !word.is_empty())
        .count()
}

pub fn normalized(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub fn clean_text(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn string_array(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub fn book_id(book: &Value) -> Option<i64> {
    book.get("id").and_then(Value::as_i64)
}

pub fn book_title(book: &Value) -> String {
    book.get("title")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

pub fn book_authors(book: &Value) -> Vec<String> {
    string_array(book.get("authors"))
}

pub fn book_identifiers(book: &Value) -> Vec<(String, String)> {
    book.get("identifiers")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    Some((
                        item.get("scheme")?.as_str()?.to_owned(),
                        item.get("value")?.as_str()?.to_owned(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn isbn_candidates(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for token in text.split(|character: char| {
        !(character.is_ascii_digit() || character == '-' || character == 'X' || character == 'x')
    }) {
        let candidate = token.trim_matches('-');
        let digits: String = candidate
            .chars()
            .filter(|character| *character != '-')
            .collect();
        let valid = match digits.len() {
            10 => valid_isbn10(&digits),
            13 => valid_isbn13(&digits),
            _ => false,
        };
        if valid && !found.iter().any(|existing| existing == &digits) {
            found.push(digits);
        }
    }
    found
}

fn valid_isbn10(value: &str) -> bool {
    let mut sum = 0;
    for (index, character) in value.chars().enumerate() {
        let digit = match character {
            'X' | 'x' if index == 9 => 10,
            _ => match character.to_digit(10) {
                Some(digit) => digit,
                None => return false,
            },
        };
        sum += digit * (10 - index as u32);
    }
    sum % 11 == 0
}

fn valid_isbn13(value: &str) -> bool {
    if !value.starts_with("978") && !value.starts_with("979") {
        return false;
    }
    let sum: u32 = value
        .chars()
        .enumerate()
        .filter_map(|(index, character)| character.to_digit(10).map(|digit| (index, digit)))
        .map(|(index, digit)| if index % 2 == 0 { digit } else { digit * 3 })
        .sum();
    sum.is_multiple_of(10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_becomes_plain_text() {
        assert_eq!(text_from_html("<p>Hello&nbsp;world</p>"), "Hello world");
        assert_eq!(word_count(" one  two\nthree "), 3);
    }

    #[test]
    fn isbn_checksums_are_validated() {
        assert_eq!(
            isbn_candidates("ISBN 978-0-441-17271-9"),
            vec!["9780441172719"]
        );
        assert_eq!(isbn_candidates("0-8044-2957-X"), vec!["080442957X"]);
        assert!(isbn_candidates("9780441172710").is_empty());
    }

    #[test]
    fn normalization_collapses_case_and_whitespace() {
        assert_eq!(normalized("  The   Hobbit "), "the hobbit");
        assert_eq!(clean_text("  The   Hobbit "), "The Hobbit");
    }
}
