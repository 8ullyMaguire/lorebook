//! Calibre-style search: a small recursive-descent parser compiled to SQL.
//!
//! The grammar is deliberately finite and explicit:
//!
//! ```text
//! expr    := or
//! or      := and ("or" and)*
//! and     := unary (("and")? unary)*
//! unary   := "not" unary | "(" expr ")" | term
//! term    := [field ":"] value
//! ```
//!
//! A bare term searches title, authors, series, tags, comments and publisher.
//! A field term searches one field. `:` is a case-insensitive contains; `=`,
//! `!=`, `<`, `<=`, `>` and `>=` compare. Numeric and date fields validate
//! their operand at parse/compile time so a typo is a message, not an empty
//! result set.
//!
//! SQL is always parameterised: values never enter the statement string. The
//! only interpolated identifiers are a custom column's numeric id, which comes
//! from `custom_columns.id` after a parameterised label lookup.

use crate::{get_book, CalibreError, Result};
use lorebook_core::Book;
use rusqlite::{params_from_iter, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Word(String),
    Quoted(String),
    LParen,
    RParen,
    Colon,
    Op(Op),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Contains,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr {
    And(Vec<Expr>),
    Or(Vec<Expr>),
    Not(Box<Expr>),
    Term {
        field: Option<String>,
        op: Op,
        value: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchPage {
    pub books: Vec<Book>,
    pub total: i64,
}

fn lex(input: &str) -> Result<Vec<Token>> {
    let mut out = Vec::new();
    let mut chars = input.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        match c {
            '(' => {
                chars.next();
                out.push(Token::LParen);
            }
            ')' => {
                chars.next();
                out.push(Token::RParen);
            }
            ':' => {
                chars.next();
                out.push(Token::Colon);
            }
            '"' => {
                chars.next();
                let mut value = String::new();
                let mut closed = false;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => {
                            closed = true;
                            break;
                        }
                        '\\' => {
                            if let Some(next) = chars.next() {
                                value.push(next);
                            }
                        }
                        _ => value.push(c),
                    }
                }
                if !closed {
                    return Err(CalibreError::Invalid("unterminated quote".into()));
                }
                out.push(Token::Quoted(value));
            }
            '<' | '>' | '=' | '!' => {
                chars.next();
                let op = match (c, chars.peek().copied()) {
                    ('<', Some('=')) => {
                        chars.next();
                        Op::Le
                    }
                    ('>', Some('=')) => {
                        chars.next();
                        Op::Ge
                    }
                    ('!', Some('=')) => {
                        chars.next();
                        Op::Ne
                    }
                    ('=', Some('=')) => {
                        chars.next();
                        Op::Eq
                    }
                    ('<', _) => Op::Lt,
                    ('>', _) => Op::Gt,
                    ('=', _) => Op::Eq,
                    ('!', _) => return Err(CalibreError::Invalid("expected != after !".into())),
                    _ => unreachable!(),
                };
                out.push(Token::Op(op));
            }
            _ => {
                let mut word = String::new();
                while let Some(&c) = chars.peek() {
                    if c.is_whitespace() || matches!(c, '(' | ')' | ':' | '"') {
                        break;
                    }
                    if matches!(c, '<' | '>' | '=' | '!') {
                        break;
                    }
                    word.push(c);
                    chars.next();
                }
                if word.is_empty() {
                    return Err(CalibreError::Invalid(format!("unexpected character {c:?}")));
                }
                out.push(Token::Word(word));
            }
        }
    }
    Ok(out)
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.at).cloned();
        self.at += 1;
        token
    }

    fn eat_keyword(&mut self, word: &str) -> bool {
        if let Some(Token::Word(w)) = self.peek() {
            if w.eq_ignore_ascii_case(word) {
                self.at += 1;
                return true;
            }
        }
        false
    }

    fn parse(&mut self) -> Result<Expr> {
        let expr = self.parse_or()?;
        if self.at != self.tokens.len() {
            return Err(CalibreError::Invalid(format!(
                "unexpected token at position {}",
                self.at
            )));
        }
        Ok(expr)
    }

    fn parse_or(&mut self) -> Result<Expr> {
        let mut parts = vec![self.parse_and()?];
        while self.eat_keyword("or") {
            parts.push(self.parse_and()?);
        }
        Ok(if parts.len() == 1 {
            parts.pop().unwrap()
        } else {
            Expr::Or(parts)
        })
    }

    fn parse_and(&mut self) -> Result<Expr> {
        let mut parts = vec![self.parse_unary()?];
        loop {
            match self.peek() {
                None | Some(Token::RParen) => break,
                Some(Token::Word(w)) if w.eq_ignore_ascii_case("or") => break,
                _ => {}
            }
            self.eat_keyword("and");
            parts.push(self.parse_unary()?);
        }
        Ok(if parts.len() == 1 {
            parts.pop().unwrap()
        } else {
            Expr::And(parts)
        })
    }

    fn parse_unary(&mut self) -> Result<Expr> {
        if self.eat_keyword("not") {
            return Ok(Expr::Not(Box::new(self.parse_unary()?)));
        }
        if self.peek() == Some(&Token::LParen) {
            self.next();
            let expr = self.parse_or()?;
            if self.next() != Some(Token::RParen) {
                return Err(CalibreError::Invalid("missing closing parenthesis".into()));
            }
            return Ok(expr);
        }
        self.parse_term()
    }

    fn parse_term(&mut self) -> Result<Expr> {
        let first = match self.next() {
            Some(Token::Word(word)) | Some(Token::Quoted(word)) => word,
            other => {
                return Err(CalibreError::Invalid(format!(
                    "expected a search term, found {other:?}"
                )))
            }
        };

        let field = if self.peek() == Some(&Token::Colon) {
            self.next();
            Some(first)
        } else {
            // A bare word is the whole term; the next token belongs to the
            // caller (an operator, a boolean keyword, or a closing paren).
            return Ok(Expr::Term {
                field: None,
                op: Op::Contains,
                value: first,
            });
        };

        let value = match self.next() {
            Some(Token::Op(op)) => {
                let value = match self.next() {
                    Some(Token::Word(word)) | Some(Token::Quoted(word)) => word,
                    other => {
                        return Err(CalibreError::Invalid(format!(
                            "expected a value after the operator, found {other:?}"
                        )))
                    }
                };
                return Ok(Expr::Term { field, op, value });
            }
            Some(Token::Word(word)) | Some(Token::Quoted(word)) => word,
            other => {
                return Err(CalibreError::Invalid(format!(
                    "expected a value after ':', found {other:?}"
                )))
            }
        };

        Ok(Expr::Term {
            field,
            op: Op::Contains,
            value,
        })
    }
}

/// Resolve Calibre's query prefixes. `@name` runs a saved search; `search:`
/// is a user-typed pass-through (Calibre's search bar shows it), so it is
/// stripped rather than searched as a bare word.
pub fn resolve_query(conn: &Connection, query: &str) -> Result<String> {
    let trimmed = query.trim();
    if let Some(name) = trimmed.strip_prefix('@') {
        let name = name.trim();
        if name.is_empty() {
            return Err(CalibreError::Invalid("@ needs a saved search name".into()));
        }
        let saved: Option<String> = conn
            .query_row(
                "SELECT query FROM saved_searches WHERE name = ?1 COLLATE NOCASE",
                [name],
                |r| r.get(0),
            )
            .optional()?;
        return saved
            .ok_or_else(|| CalibreError::Invalid(format!("unknown saved search {name:?}")));
    }
    if let Some(rest) = trimmed
        .strip_prefix("search:")
        .or_else(|| trimmed.strip_prefix("SEARCH:"))
        .or_else(|| trimmed.strip_prefix("Search:"))
    {
        let rest = rest.trim();
        if rest.is_empty() {
            return Err(CalibreError::Invalid("search: needs a query".into()));
        }
        return Ok(rest.to_string());
    }
    Ok(trimmed.to_string())
}

pub fn parse(input: &str) -> Result<Expr> {
    if input.trim().is_empty() {
        return Err(CalibreError::Invalid("empty search".into()));
    }
    let tokens = lex(input)?;
    if tokens.is_empty() {
        return Err(CalibreError::Invalid("empty search".into()));
    }
    Parser { tokens, at: 0 }.parse()
}

fn escape_like(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    for c in value.chars() {
        match c {
            '%' | '_' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

fn like(value: &str) -> String {
    format!("%{}%", escape_like(value))
}

fn compare(column: &str, op: Op, placeholder: &str, case_insensitive: bool) -> String {
    let collate = if case_insensitive {
        " COLLATE NOCASE"
    } else {
        ""
    };
    match op {
        Op::Contains => format!("{column} LIKE {placeholder} ESCAPE '\\'{collate}"),
        Op::Eq => format!("{column} = {placeholder}{collate}"),
        Op::Ne => format!("{column} != {placeholder}{collate}"),
        Op::Lt => format!("{column} < {placeholder}"),
        Op::Le => format!("{column} <= {placeholder}"),
        Op::Gt => format!("{column} > {placeholder}"),
        Op::Ge => format!("{column} >= {placeholder}"),
    }
}

fn field_term(
    field: &str,
    op: Op,
    value: &str,
    conn: &Connection,
) -> Result<(String, Vec<String>)> {
    let field = field.to_ascii_lowercase();
    // Numeric fields validate now: a non-number must be a message, not a
    // silently empty result.
    let numeric = matches!(field.as_str(), "id" | "rating" | "series_index");
    if numeric {
        value.parse::<f64>().map_err(|_| {
            CalibreError::Invalid(format!("{field}: expected a number, got {value:?}"))
        })?;
        // `id:12` is an exact match; `id:1` must not match 21.
        let op = if matches!(op, Op::Contains) {
            Op::Eq
        } else {
            op
        };
        return numeric_term(&field, op, value);
    }

    if matches!(
        field.as_str(),
        "pubdate" | "timestamp" | "modified" | "date"
    ) {
        let column = match field.as_str() {
            "modified" => "b.last_modified",
            "timestamp" => "b.timestamp",
            _ => "b.pubdate",
        };
        if let Some((start, end)) = value.split_once("..") {
            if start.trim().is_empty() || end.trim().is_empty() {
                return Err(CalibreError::Invalid(format!(
                    "{field}: a range needs both ends, got {value:?}"
                )));
            }
            let bound = |part: &str, end: bool| {
                let part = part.trim();
                if part.len() == 4 && part.chars().all(|c| c.is_ascii_digit()) {
                    if end {
                        format!("{part}-12-31")
                    } else {
                        format!("{part}-01-01")
                    }
                } else {
                    part.to_string()
                }
            };
            return Ok((
                format!("date({column}) BETWEEN date(?) AND date(?)"),
                vec![bound(start, false), bound(end, true)],
            ));
        }
        if (op == Op::Eq || op == Op::Contains)
            && value.len() == 4
            && value.chars().all(|c| c.is_ascii_digit())
        {
            return Ok((
                format!("strftime('%Y', {column}) = ?"),
                vec![value.to_string()],
            ));
        }
        let op = if matches!(op, Op::Contains) {
            Op::Eq
        } else {
            op
        };
        return Ok((
            format!("date({column}) {} date(?)", sql_op(op)),
            vec![value.to_string()],
        ));
    }

    let (sql, param) = match field.as_str() {
        "title" => (compare("b.title", op, "?", true), value.to_string()),
        "author" | "authors" => (
            format!(
                "EXISTS (SELECT 1 FROM books_authors_link l JOIN authors a ON a.id = l.author WHERE l.book = b.id AND {})",
                compare("a.name", op, "?", true)
            ),
            value.to_string(),
        ),
        "tag" | "tags" => (
            format!(
                "EXISTS (SELECT 1 FROM books_tags_link l JOIN tags t ON t.id = l.tag WHERE l.book = b.id AND {})",
                compare("t.name", op, "?", true)
            ),
            value.to_string(),
        ),
        "series" => (
            format!(
                "EXISTS (SELECT 1 FROM books_series_link l JOIN series s ON s.id = l.series WHERE l.book = b.id AND {})",
                compare("s.name", op, "?", true)
            ),
            value.to_string(),
        ),
        "publisher" | "publishers" => (
            format!(
                "EXISTS (SELECT 1 FROM books_publishers_link l JOIN publishers p ON p.id = l.publisher WHERE l.book = b.id AND {})",
                compare("p.name", op, "?", true)
            ),
            value.to_string(),
        ),
        "comments" | "comment" => (
            format!(
                "EXISTS (SELECT 1 FROM comments c WHERE c.book = b.id AND {})",
                compare("c.text", op, "?", true)
            ),
            value.to_string(),
        ),
        "format" | "formats" => (
            format!(
                "EXISTS (SELECT 1 FROM data d WHERE d.book = b.id AND {})",
                compare("d.format", op, "?", true)
            ),
            value.to_string(),
        ),
        "isbn" => (
            format!(
                "EXISTS (SELECT 1 FROM identifiers i WHERE i.book = b.id AND i.type IN ('isbn','isbn13') AND {})",
                compare("i.val", op, "?", true)
            ),
            value.to_string(),
        ),
        "identifier" => (
            format!(
                "EXISTS (SELECT 1 FROM identifiers i WHERE i.book = b.id AND {})",
                compare("i.val", op, "?", true)
            ),
            value.to_string(),
        ),
        "language" | "languages" | "lang" => (
            format!(
                "EXISTS (SELECT 1 FROM books_languages_link l JOIN languages g ON g.id = l.lang_code WHERE l.book = b.id AND {})",
                compare("g.lang_code", op, "?", true)
            ),
            value.to_string(),
        ),
        "path" => (compare("b.path", op, "?", true), value.to_string()),
        _ if field.starts_with('#') => return custom_term(&field[1..], op, value, conn),
        _ => {
            return Err(CalibreError::Invalid(format!(
                "unknown search field {field:?}"
            )))
        }
    };

    let param = if matches!(op, Op::Contains) {
        like(&param)
    } else {
        param
    };
    Ok((sql, vec![param]))
}

fn sql_op(op: Op) -> &'static str {
    match op {
        Op::Contains | Op::Eq => "=",
        Op::Ne => "!=",
        Op::Lt => "<",
        Op::Le => "<=",
        Op::Gt => ">",
        Op::Ge => ">=",
    }
}

fn numeric_term(field: &str, op: Op, value: &str) -> Result<(String, Vec<String>)> {
    let column = match field {
        "id" => "b.id",
        "rating" => {
            // ratings are normalised; the value is 0-10.
            return Ok((
                format!(
                    "EXISTS (SELECT 1 FROM books_ratings_link l JOIN ratings r ON r.id = l.rating WHERE l.book = b.id AND {})",
                    compare("r.rating", op, "?", false)
                ),
                vec![value.to_string()],
            ));
        }
        "series_index" => "b.series_index",
        _ => unreachable!(),
    };
    Ok((compare(column, op, "?", false), vec![value.to_string()]))
}

fn custom_term(
    label: &str,
    op: Op,
    value: &str,
    conn: &Connection,
) -> Result<(String, Vec<String>)> {
    let (id, datatype): (i64, String) = conn
        .query_row(
            "SELECT id, datatype FROM custom_columns WHERE label = ?1 COLLATE NOCASE",
            [label],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| CalibreError::Invalid(format!("unknown custom column #{label}: {e}")))?;
    if datatype == "composite" {
        return Err(CalibreError::Invalid(
            "composite columns cannot be searched until templates land".into(),
        ));
    }

    let table = format!("custom_column_{id}");
    let link = format!("books_custom_column_{id}_link");
    let link_exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            [&link],
            |r| r.get(0),
        )
        .unwrap_or(false);

    let numeric = matches!(
        datatype.as_str(),
        "int" | "float" | "rating" | "bool" | "datetime"
    );
    let op = if numeric && matches!(op, Op::Contains) {
        Op::Eq
    } else {
        op
    };
    let column = if link_exists {
        format!(
            "(SELECT v.value FROM {link} l JOIN {table} v ON v.id = l.value WHERE l.book = b.id)"
        )
    } else {
        format!("(SELECT c.value FROM {table} c WHERE c.book = b.id)")
    };
    let comparison = compare(&column, op, "?", !numeric);
    let param = if matches!(op, Op::Contains) {
        like(value)
    } else {
        value.to_string()
    };
    Ok((
        format!("{comparison} AND {column} IS NOT NULL"),
        vec![param],
    ))
}

fn compile(expr: &Expr, conn: &Connection) -> Result<(String, Vec<String>)> {
    match expr {
        Expr::And(parts) => {
            let mut sql = Vec::new();
            let mut params = Vec::new();
            for part in parts {
                let (s, p) = compile(part, conn)?;
                sql.push(format!("({s})"));
                params.extend(p);
            }
            Ok((sql.join(" AND "), params))
        }
        Expr::Or(parts) => {
            let mut sql = Vec::new();
            let mut params = Vec::new();
            for part in parts {
                let (s, p) = compile(part, conn)?;
                sql.push(format!("({s})"));
                params.extend(p);
            }
            Ok((sql.join(" OR "), params))
        }
        Expr::Not(inner) => {
            let (sql, params) = compile(inner, conn)?;
            Ok((format!("NOT ({sql})"), params))
        }
        Expr::Term { field, op, value } => match field {
            Some(field) => field_term(field, *op, value, conn),
            None => bare_term(*op, value, conn),
        },
    }
}

fn bare_term(op: Op, value: &str, conn: &Connection) -> Result<(String, Vec<String>)> {
    // Bare terms search the fields a person sees in the book list. The same
    // parameter is used once per field, so the vector is intentionally repeated.
    let like_value = if matches!(op, Op::Contains) {
        like(value)
    } else {
        value.to_string()
    };
    let _ = conn;
    let cmp = |column: &str| compare(column, op, "?", true);
    let sql = format!(
        "({} OR EXISTS (SELECT 1 FROM books_authors_link l JOIN authors a ON a.id = l.author WHERE l.book = b.id AND {}) \
         OR EXISTS (SELECT 1 FROM books_series_link l JOIN series s ON s.id = l.series WHERE l.book = b.id AND {}) \
         OR EXISTS (SELECT 1 FROM books_tags_link l JOIN tags t ON t.id = l.tag WHERE l.book = b.id AND {}) \
         OR EXISTS (SELECT 1 FROM comments c WHERE c.book = b.id AND {}) \
         OR EXISTS (SELECT 1 FROM books_publishers_link l JOIN publishers p ON p.id = l.publisher WHERE l.book = b.id AND {}))",
        cmp("b.title"),
        cmp("a.name"),
        cmp("s.name"),
        cmp("t.name"),
        cmp("c.text"),
        cmp("p.name"),
    );
    let param = if matches!(op, Op::Contains) {
        like_value
    } else {
        value.to_string()
    };
    Ok((sql, vec![param; 6]))
}

/// Compile and run a search. `limit` is clamped by the caller-facing command;
/// this function only enforces a non-negative offset and a positive limit.
pub fn search_books(conn: &Connection, query: &str, limit: i64, offset: i64) -> Result<SearchPage> {
    let query = resolve_query(conn, query)?;
    let expr = parse(&query)?;
    let (where_sql, params) = compile(&expr, conn)?;
    let limit = limit.clamp(1, 500);
    let offset = offset.max(0);

    let total: i64 = conn.query_row(
        &format!("SELECT count(*) FROM books b WHERE {where_sql}"),
        params_from_iter(params.iter()),
        |r| r.get(0),
    )?;

    let ids: Vec<i64> = {
        let mut stmt = conn.prepare(&format!(
            "SELECT b.id FROM books b WHERE {where_sql} ORDER BY b.sort COLLATE NOCASE, b.title COLLATE NOCASE LIMIT ? OFFSET ?"
        ))?;
        let mut all = params.clone();
        all.push(limit.to_string());
        all.push(offset.to_string());
        let rows = stmt.query_map(params_from_iter(all.iter()), |r| r.get(0))?;
        rows.collect::<std::result::Result<Vec<i64>, _>>()?
    };

    let mut books = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(book) = get_book(conn, id)? {
            books.push(book);
        }
    }
    Ok(SearchPage { books, total })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn and_binds_tighter_than_or_and_not_binds_tighter_than_and() {
        let expr = parse("dune or herbert and not sequel").unwrap();
        match expr {
            Expr::Or(parts) => {
                assert_eq!(parts.len(), 2);
                assert!(matches!(parts[0], Expr::Term { .. }));
                match &parts[1] {
                    Expr::And(parts) => {
                        assert_eq!(parts.len(), 2);
                        assert!(matches!(parts[1], Expr::Not(_)));
                    }
                    other => panic!("expected And, got {other:?}"),
                }
            }
            other => panic!("expected Or, got {other:?}"),
        }
    }

    #[test]
    fn a_quoted_value_keeps_its_spaces_and_a_colon_is_contains() {
        let expr = parse(r#"title:"Dune Messiah""#).unwrap();
        assert_eq!(
            expr,
            Expr::Term {
                field: Some("title".into()),
                op: Op::Contains,
                value: "Dune Messiah".into()
            }
        );
        let expr = parse("rating:>=8").unwrap();
        assert_eq!(
            expr,
            Expr::Term {
                field: Some("rating".into()),
                op: Op::Ge,
                value: "8".into()
            }
        );
    }

    #[test]
    fn an_unterminated_quote_is_an_error() {
        assert!(parse(r#"title:"Dune"#).is_err());
        assert!(parse("title:").is_err());
        assert!(parse("").is_err());
    }
}

/// A named query persisted in the additive `saved_searches` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSearch {
    pub id: i64,
    pub name: String,
    pub query: String,
    pub created_at: String,
}

/// List saved searches, case-insensitively by name.
pub fn list_saved_searches(conn: &Connection) -> Result<Vec<SavedSearch>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, query, created_at FROM saved_searches ORDER BY name COLLATE NOCASE",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(SavedSearch {
            id: r.get(0)?,
            name: r.get(1)?,
            query: r.get(2)?,
            created_at: r.get(3)?,
        })
    })?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}

/// Save a query under `name`, replacing the query if the name exists.
/// The query must parse; an unparseable saved search is a future bug.
pub fn save_search(conn: &Connection, name: &str, query: &str) -> Result<SavedSearch> {
    let name = name.trim();
    if name.is_empty() {
        return Err(CalibreError::Invalid("saved search name is empty".into()));
    }
    let expr = parse(query)?;
    // Compile once so a saved search cannot hide an unknown field or a
    // composite column that would fail only when someone clicks it later.
    compile(&expr, conn)?;
    conn.execute(
        "INSERT INTO saved_searches (name, query) VALUES (?1, ?2)
         ON CONFLICT(name) DO UPDATE SET query = excluded.query, created_at = CURRENT_TIMESTAMP",
        rusqlite::params![name, query.trim()],
    )?;
    conn.query_row(
        "SELECT id, name, query, created_at FROM saved_searches WHERE name = ?1 COLLATE NOCASE",
        [name],
        |r| {
            Ok(SavedSearch {
                id: r.get(0)?,
                name: r.get(1)?,
                query: r.get(2)?,
                created_at: r.get(3)?,
            })
        },
    )
    .map_err(Into::into)
}

/// Delete a saved search by name. Returns whether one existed.
pub fn delete_saved_search(conn: &Connection, name: &str) -> Result<bool> {
    let changed = conn.execute(
        "DELETE FROM saved_searches WHERE name = ?1 COLLATE NOCASE",
        [name],
    )?;
    Ok(changed > 0)
}

/// One value in the tag browser, with the number of books carrying it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FacetCount {
    pub name: String,
    pub count: i64,
    /// Dot-separated hierarchy depth: `Fantasy` is 0, `Fantasy.Epic` is 1.
    pub depth: i64,
}

/// Counts for one browser facet. The facet name is a closed set, not SQL.
pub fn facet_counts(conn: &Connection, facet: &str) -> Result<Vec<FacetCount>> {
    match facet {
        "tags" => return hierarchical_facet(conn, "tags", "books_tags_link", "tag"),
        "series" => return hierarchical_facet(conn, "series", "books_series_link", "series"),
        _ => {}
    }
    let sql = match facet {
        "authors" => {
            "SELECT a.name, count(DISTINCT l.book) AS n
             FROM authors a JOIN books_authors_link l ON l.author = a.id
             GROUP BY a.id ORDER BY n DESC, a.name COLLATE NOCASE"
        }
        "tags" => {
            "SELECT t.name, count(DISTINCT l.book) AS n
             FROM tags t JOIN books_tags_link l ON l.tag = t.id
             GROUP BY t.id ORDER BY n DESC, t.name COLLATE NOCASE"
        }
        "series" => {
            "SELECT s.name, count(DISTINCT l.book) AS n
             FROM series s JOIN books_series_link l ON l.series = s.id
             GROUP BY s.id ORDER BY n DESC, s.name COLLATE NOCASE"
        }
        "publishers" => {
            "SELECT p.name, count(DISTINCT l.book) AS n
             FROM publishers p JOIN books_publishers_link l ON l.publisher = p.id
             GROUP BY p.id ORDER BY n DESC, p.name COLLATE NOCASE"
        }
        "languages" => {
            "SELECT g.lang_code, count(DISTINCT l.book) AS n
             FROM languages g JOIN books_languages_link l ON l.lang_code = g.id
             GROUP BY g.id ORDER BY n DESC, g.lang_code COLLATE NOCASE"
        }
        "formats" => {
            "SELECT d.format, count(DISTINCT d.book) AS n
             FROM data d GROUP BY d.format ORDER BY n DESC, d.format COLLATE NOCASE"
        }
        other => {
            return Err(CalibreError::Invalid(format!(
                "unknown facet {other:?}; expected authors, tags, series, publishers, languages or formats"
            )))
        }
    };
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |r| {
        let name: String = r.get(0)?;
        Ok(FacetCount {
            depth: name.matches('.').count() as i64,
            name,
            count: r.get(1)?,
        })
    })?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}

/// A saved search with its current match count: a virtual library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualLibrary {
    pub name: String,
    pub query: String,
    pub count: i64,
}

pub fn virtual_libraries(conn: &Connection) -> Result<Vec<VirtualLibrary>> {
    let mut out = Vec::new();
    for saved in list_saved_searches(conn)? {
        let count = search_books(conn, &saved.query, 1, 0)?.total;
        out.push(VirtualLibrary {
            name: saved.name,
            query: saved.query,
            count,
        });
    }
    Ok(out)
}

/// Tags and series are hierarchical by dots. A parent's count is the union of
/// the books of every descendant (not a sum), so a book tagged both
/// `Fantasy` and `Fantasy.Epic` is counted once.
fn hierarchical_facet(
    conn: &Connection,
    entity: &str,
    link: &str,
    key: &str,
) -> Result<Vec<FacetCount>> {
    let sql = format!("SELECT e.name, l.book FROM {entity} e JOIN {link} l ON l.{key} = e.id");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
    let mut counts: BTreeMap<String, BTreeSet<i64>> = BTreeMap::new();
    for row in rows {
        let (name, book) = row?;
        let mut prefix = String::new();
        for part in name.split('.') {
            if !prefix.is_empty() {
                prefix.push('.');
            }
            prefix.push_str(part);
            counts.entry(prefix.clone()).or_default().insert(book);
        }
    }
    let mut out: Vec<FacetCount> = counts
        .into_iter()
        .map(|(name, books)| FacetCount {
            depth: name.matches('.').count() as i64,
            name,
            count: books.len() as i64,
        })
        .collect();
    out.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(out)
}
