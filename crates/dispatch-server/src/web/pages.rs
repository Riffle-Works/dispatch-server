//! The website's HTML: one plain layout, no scripts, nothing from elsewhere.
//! The website is sign in, set up a team, invite, pay, and leave or delete
//! your own account; team content never appears here, because the server
//! cannot read it.

use std::fmt::Write as _;

use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use kernel::rpc::{ErrorKind, RpcError};

use crate::accounts::User;

/// Escape text for HTML.
pub fn esc(text: &str) -> String {
    text.chars()
        .fold(String::with_capacity(text.len()), |mut out, c| {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\'' => out.push_str("&#39;"),
                c => out.push(c),
            }
            out
        })
}

const STYLE: &str = "body{font:16px/1.5 system-ui,sans-serif;max-width:40rem;margin:2rem auto;\
padding:0 1rem;color:#1a1a1a;background:#fff}@media(prefers-color-scheme:dark){body{color:#e8e8e8;\
background:#151515}a{color:#8ab4f8}}h1{font-size:1.4rem}code,.code{font-family:ui-monospace,monospace;\
background:rgba(127,127,127,.15);padding:.1rem .3rem;border-radius:4px;word-break:break-all}\
form.inline{display:inline}button{font:inherit;padding:.3rem .8rem}.note{border-left:3px solid \
#d97706;padding:.3rem .8rem}table{border-collapse:collapse}td{padding:.2rem .8rem .2rem 0}\
pre.doc{white-space:pre-wrap;font:14px/1.5 ui-monospace,monospace}";

/// A whole page.
pub fn page(user: Option<&User>, title: &str, body: &str) -> Html<String> {
    let who = match user {
        Some(u) => format!(
            "<p>Signed in as <b>@{}</b> · <a href=\"/\">Teams</a> · <form class=\"inline\" \
             method=\"post\" action=\"/auth/logout\"><button>Sign out</button></form></p>",
            esc(&u.login)
        ),
        None => String::new(),
    };
    Html(format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" \
         content=\"width=device-width,initial-scale=1\"><title>{} · Dispatch</title><style>{STYLE}\
         </style></head><body>{who}<h1>{}</h1>{body}</body></html>",
        esc(title),
        esc(title)
    ))
}

/// A page that only says something, with a status.
pub fn message(user: Option<&User>, status: StatusCode, title: &str, text: &str) -> Response {
    (status, page(user, title, &format!("<p>{}</p>", esc(text)))).into_response()
}

/// The HTTP status an error answers with.
pub fn status_of(err: &RpcError) -> StatusCode {
    match err.kind {
        ErrorKind::NotFound => StatusCode::NOT_FOUND,
        ErrorKind::Forbidden => StatusCode::FORBIDDEN,
        ErrorKind::Conflict => StatusCode::CONFLICT,
        ErrorKind::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        ErrorKind::InvalidParams | ErrorKind::InvalidRequest | ErrorKind::Parse => {
            StatusCode::BAD_REQUEST
        }
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

/// An error as a page.
pub fn error(user: Option<&User>, err: &RpcError) -> Response {
    let status = status_of(err);
    let text = if status == StatusCode::INTERNAL_SERVER_ERROR {
        "Something went wrong on the server."
    } else {
        err.message.as_str()
    };
    message(user, status, "That did not work", text)
}

/// A form with one button posting to `action`.
pub fn button(action: &str, label: &str, fields: &[(&str, &str)]) -> String {
    let hidden = fields.iter().fold(String::new(), |mut out, (k, v)| {
        let _ = write!(
            out,
            "<input type=\"hidden\" name=\"{}\" value=\"{}\">",
            esc(k),
            esc(v)
        );
        out
    });
    format!(
        "<form class=\"inline\" method=\"post\" action=\"{}\">{hidden}<button>{}</button></form>",
        esc(action),
        esc(label)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_escaped() {
        assert_eq!(
            esc("<a href='x'>&\""),
            "&lt;a href=&#39;x&#39;&gt;&amp;&quot;"
        );
    }
}
