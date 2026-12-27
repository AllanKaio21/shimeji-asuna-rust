//! Lightweight UTF-8 Java `.properties` parser.
//!
//! Supports `#` and `!` comment lines, `=`, `:`, and whitespace key/value delimiters,
//! backslash line continuations, standard escape sequences (`\n`, `\r`, `\t`, `\\`,
//! `\'`, `\"`, `\=`, `\:`, `\ `), and `\uXXXX` Unicode escapes.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use crate::error::CoreError;

/// Loads and parses a UTF-8 `.properties` file into a key-value map.
pub fn load_file(path: &Path) -> Result<HashMap<String, String>, CoreError> {
    let content = fs::read_to_string(path).map_err(|source| CoreError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(parse(&content))
}

/// Parses Java `.properties` content into a key-value map.
///
/// Duplicate keys overwrite earlier entries, matching `java.util.Properties`.
pub fn parse(input: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let logical_lines = join_continued_lines(input);

    for line in logical_lines {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
            continue;
        }
        if let Some((raw_key, raw_val)) = split_key_value(trimmed) {
            let key = unescape(raw_key);
            let value = unescape(raw_val);
            map.insert(key, value);
        }
    }

    map
}

/// Joins lines ending with an odd number of trailing backslashes.
fn join_continued_lines(input: &str) -> Vec<String> {
    let stripped = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut continuing = false;

    for raw_line in stripped.lines() {
        let line = if continuing {
            raw_line.trim_start()
        } else {
            raw_line
        };

        if has_odd_trailing_backslashes(line) {
            let end = line.len().saturating_sub(1);
            current.push_str(&line[..end]);
            continuing = true;
        } else {
            current.push_str(line);
            lines.push(std::mem::take(&mut current));
            continuing = false;
        }
    }

    if continuing && !current.is_empty() {
        lines.push(current);
    }

    lines
}

fn has_odd_trailing_backslashes(s: &str) -> bool {
    let count = s.bytes().rev().take_while(|b| *b == b'\\').count();
    count % 2 == 1
}

/// Splits a trimmed logical line into `(raw_key, raw_value)` honoring escaped delimiters.
fn split_key_value(line: &str) -> Option<(&str, &str)> {
    let mut escaped = false;
    let mut key_end = line.len();
    let mut val_start = line.len();
    let mut found_delim = false;

    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '=' || ch == ':' || ch == ' ' || ch == '\t' || ch == '\x0c' {
            key_end = idx;
            val_start = idx;
            found_delim = true;
            break;
        }
    }

    if !found_delim {
        return Some((line, ""));
    }

    let key = &line[..key_end];
    let rest = &line[val_start..];
    let rest = rest.trim_start_matches([' ', '\t', '\x0c']);
    let rest = if let Some(after_sep) = rest.strip_prefix(['=', ':']) {
        after_sep.trim_start_matches([' ', '\t', '\x0c'])
    } else {
        rest
    };

    Some((key, rest))
}

/// Unescapes standard Java `.properties` escapes and `\uXXXX` sequences.
fn unescape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('f') => out.push('\x0c'),
            Some('\\') => out.push('\\'),
            Some('u') => {
                let mut hex = String::with_capacity(4);
                for _ in 0..4 {
                    if let Some(h) = chars.next() {
                        hex.push(h);
                    }
                }
                if let Ok(code) = u32::from_str_radix(&hex, 16) {
                    if let Some(decoded) = char::from_u32(code) {
                        out.push(decoded);
                        continue;
                    }
                }
                out.push_str("\\u");
                out.push_str(&hex);
            }
            Some(other) => out.push(other),
            None => {}
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_comments_delimiters_and_whitespace() {
        let input = "\
# comment line
! another comment
a = 1
b: 2
c 3
d\\=key = value=with=eq
empty_key
";
        let map = parse(input);
        assert_eq!(map.get("a").map(String::as_str), Some("1"));
        assert_eq!(map.get("b").map(String::as_str), Some("2"));
        assert_eq!(map.get("c").map(String::as_str), Some("3"));
        assert_eq!(map.get("d=key").map(String::as_str), Some("value=with=eq"));
        assert_eq!(map.get("empty_key").map(String::as_str), Some(""));
        assert_eq!(map.len(), 5);
    }

    #[test]
    fn parses_continuations_and_escapes() {
        let input = "msg=Ol\\u00e1, \\\n  Asuna!\\nLinha 2\\tOK\\\\fim\n";
        let map = parse(input);
        assert_eq!(
            map.get("msg").map(String::as_str),
            Some("Olá, Asuna!\nLinha 2\tOK\\fim")
        );
    }

    #[test]
    fn handles_even_trailing_backslashes_without_continuation() {
        let input = "path=C:\\\\Temp\\\\\nnext=ok\n";
        let map = parse(input);
        assert_eq!(map.get("path").map(String::as_str), Some("C:\\Temp\\"));
        assert_eq!(map.get("next").map(String::as_str), Some("ok"));
    }

    #[test]
    fn handles_utf8_bom() {
        let input = "\u{feff}lang=pt-BR\n";
        let map = parse(input);
        assert_eq!(map.get("lang").map(String::as_str), Some("pt-BR"));
    }
}
