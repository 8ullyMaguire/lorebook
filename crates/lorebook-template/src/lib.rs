//! A deliberately small template language.
//!
//! Calibre's template language is a programming language; this is the subset
//! composite columns and display templates need: literal text, `{field}`,
//! `{field:function(args)}`, `{field:number-format}` and `{{`/`}}` escapes.
//! Functions live in a fixed registry validated at parse time, so a typo is an
//! error when the column is created, not an empty cell later.
//!
//! Numeric format: `{series_index:0>2.0f}` means fill `0`, align right, width 2,
//! zero decimals, float. `{rating:>3}` means spaces, right, width 3, integer.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TemplateError {
    #[error("unclosed placeholder at byte {0}")]
    Unclosed(usize),
    #[error("empty placeholder")]
    Empty,
    #[error("unknown function {0:?}")]
    UnknownFunction(String),
    #[error("bad function arguments for {0:?}")]
    BadArguments(String),
    #[error("bad number format {0:?}")]
    BadFormat(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum Segment {
    Text(String),
    Field {
        name: String,
        spec: Option<String>,
    },
    For {
        var: String,
        list: String,
        body: Vec<Segment>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Template {
    segments: Vec<Segment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Align {
    Left,
    Right,
}

impl Template {
    /// Parse a Lorebook template, or translate the common Calibre `program:`
    /// shape. Calibre stores `first_matching_cmp($#word_count, ...)`; mapping
    /// that to the fixed registry keeps imported composite columns readable
    /// without porting Calibre's whole expression language.
    pub fn parse_program(input: &str) -> Result<Self, TemplateError> {
        let trimmed = input.trim_start();
        let Some(body) = trimmed.strip_prefix("program:") else {
            return Self::parse(input);
        };
        let body = body.trim();
        if let Some(loop_input) = body.strip_prefix("for ") {
            return Self::parse_for(loop_input);
        }
        let (field, spec) = if let Some(args) = body
            .strip_prefix("first_matching_cmp(")
            .and_then(|args| args.strip_suffix(')'))
        {
            let args = split_args(args);
            match args.split_first() {
                Some((field, rest)) if field.starts_with('$') && !rest.is_empty() => (
                    field.trim_start_matches('$').trim_start_matches('#'),
                    format!("first_matching_cmp({})", rest.join(",")),
                ),
                _ => return Self::parse(input),
            }
        } else if let Some(field) = body.strip_prefix('$') {
            (field.trim_start_matches('#'), String::new())
        } else {
            return Err(TemplateError::BadArguments("program".into()));
        };
        if field.is_empty() {
            return Err(TemplateError::BadArguments("program".into()));
        }
        if spec.is_empty() {
            Self::parse(&format!("{{{field}}}"))
        } else {
            Self::parse(&format!("{{{field}:{spec}}}"))
        }
    }

    /// The common GPM loop shape: `for author in $authors: $author & ', ' rof`.
    /// The body supports `$field` references, quoted literals and `&`
    /// concatenation; arbitrary GPM expressions remain a visible error.
    fn parse_for(input: &str) -> Result<Self, TemplateError> {
        let Some((header, rest)) = input.split_once(':') else {
            return Err(TemplateError::BadArguments("program loop".into()));
        };
        let Some((var, list)) = header.trim().split_once(" in ") else {
            return Err(TemplateError::BadArguments("program loop".into()));
        };
        let var = var.trim();
        let list = list
            .trim()
            .strip_prefix('$')
            .ok_or_else(|| TemplateError::BadArguments("program loop".into()))?
            .trim_start_matches('#');
        if var.is_empty() || list.is_empty() {
            return Err(TemplateError::BadArguments("program loop".into()));
        }
        let Some(end) = rest.rfind("rof") else {
            return Err(TemplateError::BadArguments("program loop".into()));
        };
        let tail = rest[end + 3..].trim();
        if !tail.is_empty() && tail != ";" {
            return Err(TemplateError::BadArguments("program loop".into()));
        }
        let body = parse_loop_body(&rest[..end])?;
        Ok(Template {
            segments: vec![Segment::For {
                var: var.to_string(),
                list: list.to_string(),
                body,
            }],
        })
    }

    pub fn parse(input: &str) -> Result<Self, TemplateError> {
        let mut segments = Vec::new();
        let mut text = String::new();
        let mut chars = input.char_indices().peekable();
        while let Some((at, c)) = chars.next() {
            match c {
                '{' => {
                    if matches!(chars.peek(), Some((_, '{'))) {
                        chars.next();
                        text.push('{');
                        continue;
                    }
                    if !text.is_empty() {
                        segments.push(Segment::Text(std::mem::take(&mut text)));
                    }
                    let mut body = String::new();
                    let mut closed = false;
                    for (_, body_char) in chars.by_ref() {
                        if body_char == '}' {
                            closed = true;
                            break;
                        }
                        if body_char == '{' {
                            return Err(TemplateError::Unclosed(at));
                        }
                        body.push(body_char);
                    }
                    if !closed {
                        return Err(TemplateError::Unclosed(at));
                    }
                    let body = body.trim();
                    if body.is_empty() {
                        return Err(TemplateError::Empty);
                    }
                    let (name, spec) = match body.split_once(':') {
                        Some((name, spec)) => (name.trim(), Some(spec.trim().to_string())),
                        None => (body, None),
                    };
                    if name.is_empty() {
                        return Err(TemplateError::Empty);
                    }
                    if let Some(spec) = spec.as_deref() {
                        validate_spec(spec)?;
                    }
                    segments.push(Segment::Field {
                        name: name.to_string(),
                        spec,
                    });
                }
                '}' => {
                    if matches!(chars.peek(), Some((_, '}'))) {
                        chars.next();
                    }
                    text.push('}');
                }
                _ => text.push(c),
            }
        }
        if !text.is_empty() {
            segments.push(Segment::Text(text));
        }
        Ok(Template { segments })
    }

    pub fn render(&self, context: &HashMap<String, String>) -> String {
        render_segments(&self.segments, context)
    }
}

fn render_segments(segments: &[Segment], context: &HashMap<String, String>) -> String {
    let mut out = String::new();
    for segment in segments {
        match segment {
            Segment::Text(text) => out.push_str(text),
            Segment::Field { name, spec } => {
                let value = context.get(name).map(String::as_str).unwrap_or("");
                out.push_str(&apply_spec(value, spec.as_deref()));
            }
            Segment::For { var, list, body } => {
                let raw = context.get(list).map(String::as_str).unwrap_or("");
                let separator = if list == "authors" { '&' } else { ',' };
                for item in raw
                    .split(separator)
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                {
                    let mut scoped = context.clone();
                    scoped.insert(var.clone(), item.to_string());
                    out.push_str(&render_segments(body, &scoped));
                }
            }
        }
    }
    out
}

fn parse_loop_body(body: &str) -> Result<Vec<Segment>, TemplateError> {
    let mut segments = Vec::new();
    let mut text = String::new();
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '$' => {
                if !text.is_empty() {
                    segments.push(Segment::Text(std::mem::take(&mut text)));
                }
                let mut name = String::new();
                while let Some(next) = chars.peek() {
                    if next.is_alphanumeric() || *next == '_' || *next == '#' {
                        name.push(*next);
                        chars.next();
                    } else {
                        break;
                    }
                }
                if name.is_empty() {
                    return Err(TemplateError::BadArguments("program loop".into()));
                }
                segments.push(Segment::Field {
                    name: name.trim_start_matches('#').to_string(),
                    spec: None,
                });
            }
            '\'' | '"' => {
                let quote = c;
                let mut literal = String::new();
                let mut closed = false;
                for next in chars.by_ref() {
                    if next == quote {
                        closed = true;
                        break;
                    }
                    literal.push(next);
                }
                if !closed {
                    return Err(TemplateError::BadArguments("program loop".into()));
                }
                text.push_str(&literal);
            }
            '&' => {}
            _ if c.is_whitespace() => {
                if !text.is_empty() && !text.ends_with(' ') {
                    text.push(' ');
                }
            }
            _ => text.push(c),
        }
    }
    if !text.is_empty() {
        segments.push(Segment::Text(text));
    }
    Ok(segments)
}

fn validate_spec(spec: &str) -> Result<(), TemplateError> {
    for part in spec.split('|') {
        let part = part.trim();
        if part.is_empty() {
            return Err(TemplateError::BadFormat(spec.to_string()));
        }
        if let Some((name, args)) = parse_call(part) {
            if !is_function(name) {
                return Err(TemplateError::UnknownFunction(name.to_string()));
            }
            validate_args(name, args)?;
        } else {
            parse_number_format(part)?;
        }
    }
    Ok(())
}

/// The fixed function registry. This is the public contract: a template that
/// names anything else fails at parse time, and this list is what the docs and
/// tests agree on.
pub const FUNCTIONS: &[&str] = &[
    "uppercase",
    "lowercase",
    "titlecase",
    "capitalize",
    "trim",
    "substr",
    "default",
    "ifempty",
    "first_matching_cmp",
    "round",
    "strlen",
    "contains",
    "startswith",
    "endswith",
    "replace",
    "mod",
    "format_number",
    "select",
    "list_count",
    "list_item",
];

pub fn functions() -> &'static [&'static str] {
    FUNCTIONS
}

fn is_function(name: &str) -> bool {
    FUNCTIONS.contains(&name)
}

fn parse_call(part: &str) -> Option<(&str, &str)> {
    let open = part.find('(')?;
    if !part.ends_with(')') {
        return None;
    }
    Some((part[..open].trim(), &part[open + 1..part.len() - 1]))
}

fn validate_args(name: &str, args: &str) -> Result<(), TemplateError> {
    let args: Vec<&str> = split_args(args);
    let ok = match name {
        "substr" => args.len() == 2 && args.iter().all(|a| a.parse::<usize>().is_ok()),
        "round" => args.len() == 1 && args[0].parse::<usize>().is_ok(),
        "default" | "ifempty" => args.len() == 1,
        "contains" | "startswith" | "endswith" => args.len() == 1,
        "replace" => args.len() == 2,
        "list_item" => args.len() == 2 && args[0].parse::<isize>().is_ok(),
        "select" | "list_count" => args.len() == 1,
        "mod" | "format_number" => args.len() == 1,
        "first_matching_cmp" => args.len() >= 3 && (args.len() - 1).is_multiple_of(2),
        _ => args.is_empty(),
    };
    if ok {
        Ok(())
    } else {
        Err(TemplateError::BadArguments(name.to_string()))
    }
}

fn split_args(args: &str) -> Vec<&str> {
    if args.trim().is_empty() {
        return Vec::new();
    }
    // `{tags:list_count(,)}` passes the comma itself as the separator. A lone
    // comma is therefore one argument, not two empty ones.
    if args.trim() == "," {
        return vec![","];
    }
    // Split on commas that are not inside quotes, so `list_item(0, ',')` keeps
    // its separator as one argument.
    let mut parts = Vec::new();
    let mut start = 0;
    let mut quote = None;
    for (index, character) in args.char_indices() {
        match quote {
            Some(open) if character == open => quote = None,
            Some(_) => {}
            None if character == '\'' || character == '"' => quote = Some(character),
            None if character == ',' => {
                parts.push(args[start..index].trim());
                start = index + 1;
            }
            None => {}
        }
    }
    parts.push(args[start..].trim());
    parts
}

fn apply_spec(value: &str, spec: Option<&str>) -> String {
    let Some(spec) = spec else {
        return value.to_string();
    };
    let mut out = value.to_string();
    for part in spec.split('|') {
        let part = part.trim();
        if let Some((name, args)) = parse_call(part) {
            let args = split_args(args);
            out = apply_function(&out, name, &args);
        } else if let Ok(format) = parse_number_format(part) {
            out = format_number(&out, &format);
        }
    }
    out
}

fn apply_function(value: &str, name: &str, args: &[&str]) -> String {
    match name {
        "uppercase" => value.to_uppercase(),
        "lowercase" => value.to_lowercase(),
        "titlecase" => value
            .split_whitespace()
            .map(capitalize)
            .collect::<Vec<_>>()
            .join(" "),
        "capitalize" => capitalize(value),
        "trim" => value.trim().to_string(),
        "substr" => {
            let start = args[0].parse::<usize>().unwrap_or(0);
            let len = args[1].parse::<usize>().unwrap_or(0);
            value.chars().skip(start).take(len).collect()
        }
        "default" | "ifempty" => {
            if value.trim().is_empty() {
                unquote(args[0]).to_string()
            } else {
                value.to_string()
            }
        }
        "first_matching_cmp" => {
            let Ok(number) = value.trim().parse::<f64>() else {
                return unquote(args.last().copied().unwrap_or("")).to_string();
            };
            let mut index = 0;
            while index + 1 < args.len() {
                let limit = args[index].parse::<f64>().unwrap_or(f64::INFINITY);
                if number < limit {
                    return unquote(args[index + 1]).to_string();
                }
                index += 2;
            }
            unquote(args.last().copied().unwrap_or("")).to_string()
        }
        "round" => {
            let digits = args[0].parse::<usize>().unwrap_or(0);
            match value.parse::<f64>() {
                Ok(number) => format!("{number:.digits$}"),
                Err(_) => value.to_string(),
            }
        }
        "strlen" => value.chars().count().to_string(),
        "contains" => boolean(value.contains(unquote(args[0]))),
        "startswith" => boolean(value.starts_with(unquote(args[0]))),
        "endswith" => boolean(value.ends_with(unquote(args[0]))),
        "replace" => value.replace(unquote(args[0]), unquote(args[1])),
        "mod" => match (value.trim().parse::<f64>(), args[0].parse::<f64>()) {
            (Ok(number), Ok(divisor)) if divisor != 0.0 => {
                let remainder = number % divisor;
                if remainder.fract() == 0.0 {
                    format!("{}", remainder as i64)
                } else {
                    remainder.to_string()
                }
            }
            _ => value.to_string(),
        },
        "format_number" => {
            let digits = args[0].parse::<usize>().unwrap_or(0);
            match value.trim().parse::<f64>() {
                Ok(number) => format!("{number:.digits$}"),
                Err(_) => value.to_string(),
            }
        }
        "select" => {
            let key = unquote(args[0]);
            value
                .split(',')
                .filter_map(|pair| pair.split_once(':'))
                .find(|(id, _)| id.trim().eq_ignore_ascii_case(key))
                .map(|(_, found)| found.trim().to_string())
                .unwrap_or_default()
        }
        "list_count" => value
            .split(unquote(args[0]))
            .filter(|item| !item.trim().is_empty())
            .count()
            .to_string(),
        "list_item" => {
            let items: Vec<&str> = value
                .split(unquote(args[1]))
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .collect();
            let index = args[0].parse::<isize>().unwrap_or(0);
            let index = if index < 0 {
                items.len() as isize + index
            } else {
                index
            };
            index
                .try_into()
                .ok()
                .and_then(|index: usize| items.get(index))
                .copied()
                .unwrap_or("")
                .to_string()
        }
        _ => value.to_string(),
    }
}

fn boolean(value: bool) -> String {
    if value {
        "1".to_string()
    } else {
        String::new()
    }
}

fn unquote(value: &str) -> &str {
    value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
        .unwrap_or(value)
}

fn capitalize(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

#[derive(Debug)]
struct NumberFormat {
    fill: char,
    align: Align,
    width: usize,
    precision: Option<usize>,
    float: bool,
}

fn parse_number_format(spec: &str) -> Result<NumberFormat, TemplateError> {
    let (fill, align, rest) = if let Some(at) = spec.find(['<', '>']) {
        let fill = spec[..at].chars().next().unwrap_or(' ');
        let align = if spec[at..].starts_with('<') {
            Align::Left
        } else {
            Align::Right
        };
        (fill, align, &spec[at + 1..])
    } else {
        (' ', Align::Right, spec)
    };
    let (number_part, float) = match rest.strip_suffix(['f', 'g']) {
        Some(part) => (part, true),
        None => (rest, false),
    };
    let (width, precision) = match number_part.split_once('.') {
        Some((width, precision)) => (width, Some(precision)),
        None => (number_part, None),
    };
    let width = width
        .parse::<usize>()
        .map_err(|_| TemplateError::BadFormat(spec.to_string()))?;
    let precision = precision
        .map(|p| p.parse::<usize>())
        .transpose()
        .map_err(|_| TemplateError::BadFormat(spec.to_string()))?;
    Ok(NumberFormat {
        fill,
        align,
        width,
        precision,
        float,
    })
}

fn format_number(value: &str, format: &NumberFormat) -> String {
    let number = match value.parse::<f64>() {
        Ok(number) if number.is_finite() => number,
        _ => return value.to_string(),
    };
    let mut out = match format.precision {
        Some(precision) => format!("{number:.precision$}"),
        None if format.float => number.to_string(),
        None => format!("{number:.0}"),
    };
    if out.chars().count() < format.width {
        let pad = format.width - out.chars().count();
        let fill: String = std::iter::repeat_n(format.fill, pad).collect();
        out = match format.align {
            Align::Left => format!("{out}{fill}"),
            Align::Right => format!("{fill}{out}"),
        };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> HashMap<String, String> {
        HashMap::from([
            ("title".into(), "dune messiah".into()),
            ("series_index".into(), "1".into()),
            ("series".into(), "".into()),
        ])
    }

    #[test]
    fn literal_and_field_render() {
        let t = Template::parse("Title: {title}").unwrap();
        assert_eq!(t.render(&ctx()), "Title: dune messiah");
    }

    #[test]
    fn functions_chain_and_titlecase() {
        let t = Template::parse("{title:titlecase()}").unwrap();
        assert_eq!(t.render(&ctx()), "Dune Messiah");
        let t = Template::parse("{title:uppercase()|substr(0,4)}").unwrap();
        assert_eq!(t.render(&ctx()), "DUNE");
    }

    #[test]
    fn default_covers_an_empty_field() {
        let t = Template::parse("{series:default(\"standalone\")}").unwrap();
        assert_eq!(t.render(&ctx()), "standalone");
    }

    #[test]
    fn calibre_program_prefix_translates_first_matching_cmp() {
        let mut context = ctx();
        context.insert("word_count".into(), "1200".into());
        let t = Template::parse_program(
            "program: first_matching_cmp($#word_count, 1000, 'short', 50000, 'medium', 'long')",
        )
        .unwrap();
        assert_eq!(t.render(&context), "medium");
        let t = Template::parse_program("program: $#series").unwrap();
        assert_eq!(t.render(&context), "");
        assert!(Template::parse_program("program: nosuch($title)").is_err());
    }

    #[test]
    fn first_matching_cmp_returns_the_first_branch() {
        let mut context = ctx();
        context.insert("word_count".into(), "1200".into());
        let t = Template::parse(
            "{word_count:first_matching_cmp(1000,\"short\",50000,\"medium\",\"long\")}",
        )
        .unwrap();
        assert_eq!(t.render(&context), "medium");
        let t = Template::parse(
            "{word_count:first_matching_cmp(500,\"tiny\",999,\"small\",\"large\")}",
        )
        .unwrap();
        assert_eq!(t.render(&context), "large");
        assert!(Template::parse("{word_count:first_matching_cmp(1,\"x\")}").is_err());
    }

    #[test]
    fn number_formats_pad_and_round() {
        let t = Template::parse("{series_index:0>2.0f}").unwrap();
        assert_eq!(t.render(&ctx()), "01");
        let t = Template::parse("{series_index:>3.2f}").unwrap();
        assert_eq!(t.render(&ctx()), "1.00");
    }

    #[test]
    fn literal_braces_are_escaped() {
        let t = Template::parse("{{title}} = {title}").unwrap();
        assert_eq!(t.render(&ctx()), "{title} = dune messiah");
    }

    #[test]
    fn calibre_program_loops_join_multi_value_fields() {
        let mut context = ctx();
        context.insert("authors".into(), "Frank Herbert & Brian Herbert".into());
        let t = Template::parse_program(
            "program:\n\tfor author in $authors:\n\t\t$author & ' / '\n\trof",
        )
        .unwrap();
        assert_eq!(t.render(&context), "Frank Herbert / Brian Herbert / ");
        assert!(Template::parse_program("program: for author in authors: $author rof").is_err());
        assert!(Template::parse_program("program: for author in $authors: $author").is_err());
    }

    #[test]
    fn comparison_and_string_functions_match_calibre_shapes() {
        let mut context = ctx();
        context.insert("title".into(), "Dune Messiah".into());
        context.insert("series_index".into(), "5".into());

        assert_eq!(
            Template::parse("{title:strlen()}")
                .unwrap()
                .render(&context),
            "12"
        );
        assert_eq!(
            Template::parse("{title:contains(\"Messiah\")}")
                .unwrap()
                .render(&context),
            "1"
        );
        assert_eq!(
            Template::parse("{title:contains(\"Emma\")}")
                .unwrap()
                .render(&context),
            ""
        );
        assert_eq!(
            Template::parse("{title:startswith(\"Dune\")}")
                .unwrap()
                .render(&context),
            "1"
        );
        assert_eq!(
            Template::parse("{title:endswith(\"Messiah\")}")
                .unwrap()
                .render(&context),
            "1"
        );
        assert_eq!(
            Template::parse("{title:replace(\" \", \"_\")}")
                .unwrap()
                .render(&context),
            "Dune_Messiah"
        );
        assert_eq!(
            Template::parse("{series_index:mod(2)}")
                .unwrap()
                .render(&context),
            "1"
        );
        assert_eq!(
            Template::parse("{series_index:format_number(2)}")
                .unwrap()
                .render(&context),
            "5.00"
        );
        assert_eq!(
            Template::parse("{title:contains()}").unwrap_err(),
            TemplateError::BadArguments("contains".into())
        );
    }

    #[test]
    fn identifier_and_list_functions_follow_calibre_semantics() {
        let mut context = ctx();
        context.insert(
            "identifiers".into(),
            "isbn:9780441172719, amazon:B000FC1PWA".into(),
        );
        context.insert("tags".into(), "space opera,adventure, ,dune".into());

        assert_eq!(
            Template::parse("{identifiers:select(isbn)}")
                .unwrap()
                .render(&context),
            "9780441172719"
        );
        assert_eq!(
            Template::parse("{identifiers:select(ISBN)}")
                .unwrap()
                .render(&context),
            "9780441172719"
        );
        assert_eq!(
            Template::parse("{identifiers:select(asin)}")
                .unwrap()
                .render(&context),
            ""
        );
        assert_eq!(
            Template::parse("{tags:list_count(,)}")
                .unwrap()
                .render(&context),
            "3"
        );
        assert_eq!(
            Template::parse("{tags:list_item(0,',')}")
                .unwrap()
                .render(&context),
            "space opera"
        );
        assert_eq!(
            Template::parse("{tags:list_item(-1,',')}")
                .unwrap()
                .render(&context),
            "dune"
        );
        assert_eq!(
            Template::parse("{tags:list_item(9,',')}")
                .unwrap()
                .render(&context),
            ""
        );
        assert_eq!(
            Template::parse("{tags:list_count()}").unwrap_err(),
            TemplateError::BadArguments("list_count".into())
        );
    }

    #[test]
    fn the_fixed_registry_is_the_documented_set() {
        assert_eq!(FUNCTIONS.len(), 20);
        for name in FUNCTIONS {
            assert!(is_function(name), "{name}");
        }
        assert!(!is_function("list_join"), "not part of the fixed registry");
    }

    #[test]
    fn bad_templates_are_errors_at_parse_time() {
        assert_eq!(
            Template::parse("{title").unwrap_err(),
            TemplateError::Unclosed(0)
        );
        assert_eq!(Template::parse("{}").unwrap_err(), TemplateError::Empty);
        assert!(matches!(
            Template::parse("{title:nosuch()}").unwrap_err(),
            TemplateError::UnknownFunction(_)
        ));
        assert!(Template::parse("{title:0>x}").is_err());
    }
}
