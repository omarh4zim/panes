//! The page (`web/`), embedded in the exe and served on `https://panes.localhost/`.
use std::borrow::Cow;
use wry::http::{header::CONTENT_TYPE, Request, Response, StatusCode};

/// (path, bytes, MIME type)
const FILES: &[(&str, &[u8], &str)] = &[
    (
        "/index.html",
        include_bytes!("../../web/index.html"),
        "text/html; charset=utf-8",
    ),
    (
        "/style.css",
        include_bytes!("../../web/style.css"),
        "text/css; charset=utf-8",
    ),
    (
        "/app.js",
        include_bytes!("../../web/app.js"),
        "text/javascript; charset=utf-8",
    ),
    (
        "/icons.js",
        include_bytes!("../../web/icons.js"),
        "text/javascript; charset=utf-8",
    ),
    (
        "/motion.js",
        include_bytes!("../../web/motion.js"),
        "text/javascript; charset=utf-8",
    ),
    (
        "/vendor/preact-htm.js",
        include_bytes!("../../web/vendor/preact-htm.js"),
        "text/javascript; charset=utf-8",
    ),
    (
        "/logo.svg",
        include_bytes!("../../web/logo.svg"),
        "image/svg+xml",
    ),
];

/// The embedded file for a request path ("/" is the page).
pub fn lookup(path: &str) -> Option<(&'static [u8], &'static str)> {
    let path = if path == "/" { "/index.html" } else { path };
    FILES
        .iter()
        .find(|(p, _, _)| *p == path)
        .map(|(_, b, m)| (*b, *m))
}

pub fn respond(req: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let built = match lookup(req.uri().path()) {
        Some((bytes, mime)) => Response::builder()
            .header(CONTENT_TYPE, mime)
            .body(Cow::Borrowed(bytes)),
        None => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Cow::Borrowed(&b"not found"[..])),
    };
    built.unwrap_or_else(|_| Response::new(Cow::Borrowed(&b""[..])))
}

#[cfg(test)]
mod tests {
    #[test]
    fn serves_the_page_and_scripts() {
        let (html, mime) = super::lookup("/").unwrap();
        assert!(mime.starts_with("text/html"));
        let html = std::str::from_utf8(html).unwrap();
        assert!(html.contains("app.js"));
        assert!(super::lookup("/app.js").is_some());
        assert!(super::lookup("/../Cargo.toml").is_none());
        assert!(super::lookup("/nope").is_none());
    }
}
