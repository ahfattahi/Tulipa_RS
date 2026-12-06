//! The web frontend, embedded in the executable.

use include_dir::{include_dir, Dir};

use crate::api::Reply;

static UI: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/ui");

fn mime(path: &str) -> &'static str {
    match path.rsplit_once('.').map(|(_, extension)| extension) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "geojson") => "application/json",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("svg") => "image/svg+xml",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

pub fn serve(path: &str) -> Reply {
    let relative = path.trim_start_matches('/');
    let relative = if relative.is_empty() { "index.html" } else { relative };
    match UI.get_file(relative) {
        Some(file) => Reply::Bytes {
            status: 200,
            mime: mime(relative),
            body: file.contents().to_vec(),
        },
        None => Reply::Bytes {
            status: 404,
            mime: "text/plain; charset=utf-8",
            body: format!("not found: {path}").into_bytes(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_index_and_rejects_unknown_files() {
        assert!(matches!(serve("/"), Reply::Bytes { status: 200, mime: "text/html; charset=utf-8", .. }));
        assert!(matches!(serve("/../Cargo.toml"), Reply::Bytes { status: 404, .. }));
    }
}
