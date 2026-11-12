//! The server's log: one line per event on stderr, `key=value` pairs.
//!
//! Logs are a leak, so only what [`Field`] allows reaches them: names the
//! server chose, ids it made, numbers and error kinds. Never a request's
//! params, a sealed value, a token, a cookie, a query string or a path that
//! carries a secret.

use std::fmt::Write as _;
use std::io::Write as _;

/// A value safe to log.
#[derive(Debug, Clone, Copy)]
pub enum Field<'a> {
    /// A word the server chose or an id it made: a method from the table, a
    /// team id, an error kind.
    Word(&'a str),
    Num(i64),
}

/// Write one line: `event key=value …`.
pub fn line(event: &str, fields: &[(&str, Field<'_>)]) {
    let mut out = String::from(event);
    for (key, value) in fields {
        let _ = match value {
            Field::Word(w) => write!(out, " {key}={}", clean(w)),
            Field::Num(n) => write!(out, " {key}={n}"),
        };
    }
    out.push('\n');
    let _ = std::io::stderr().lock().write_all(out.as_bytes());
}

/// A word with anything but id characters replaced, so nothing a caller
/// sent can forge a line or smuggle text in.
fn clean(word: &str) -> String {
    word.chars()
        .take(64)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/') {
                c
            } else {
                '?'
            }
        })
        .collect()
}

/// A request path as logged: the path that names an invite's token is cut
/// to its route.
pub fn path(path: &str) -> String {
    if path.starts_with("/join/") {
        "/join/redacted".into()
    } else {
        path.chars().take(80).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_cannot_smuggle_text() {
        assert_eq!(clean("a b\nc=d"), "a?b?c?d");
        assert_eq!(path("/join/SECRET"), "/join/redacted");
    }
}
