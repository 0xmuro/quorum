// SPDX-License-Identifier: AGPL-3.0-only
//! Router: static files, single-page app fallback and health check.

use crate::headers::{Csp, layers};
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use std::convert::Infallible;
use std::path::Path;
use tower::ServiceExt;
use tower::service_fn;
use tower_http::services::{ServeDir, ServeFile};

/// A last segment with an extension is a file request; anything else is a client route.
fn is_file_request(path: &str) -> bool {
    path.rsplit('/').next().is_some_and(|last| last.contains('.'))
}

/// Router for the built client in `web_root`.
///
/// * existing files are served; a client that takes brotli gets the prebuilt `.br` if present (see
///   `apps/web/tools/precompress.mjs`), with the original type, `Content-Encoding: br` and `Vary:
///   Accept-Encoding`; nothing is compressed per request;
/// * a missing file with an extension is a 404, so broken asset links show;
/// * other paths get `index.html` with status 200 for the client router;
/// * `/healthz` answers `ok`;
/// * every response carries the headers of the [`crate::Csp`] policy.
pub fn app(web_root: &Path, csp: &Csp) -> Router {
    // All client routes serve the same file, with its brotli variant.
    let index = ServeFile::new(web_root.join("index.html")).precompressed_br();
    let spa = service_fn(move |request: Request<Body>| {
        let index = index.clone();
        async move {
            let response = if is_file_request(request.uri().path()) {
                StatusCode::NOT_FOUND.into_response()
            } else {
                match index.oneshot(request).await {
                    Ok(response) => response.into_response(),
                    Err(never) => match never {},
                }
            };
            Ok::<_, Infallible>(response)
        }
    });
    let files = ServeDir::new(web_root)
        .precompressed_br()
        .append_index_html_on_directories(true)
        .fallback(spa);

    let mut router =
        Router::new().route("/healthz", get(|| async { "ok" })).fallback_service(files);
    for layer in layers(csp) {
        router = router.layer(layer);
    }
    router
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::header;
    use std::fs;

    fn site() -> (tempfile::TempDir, Router) {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("index.html"), "<!doctype html><title>q</title>").unwrap();
        fs::write(dir.path().join("app.js"), "console.log(1)").unwrap();
        fs::create_dir(dir.path().join("secret-dir")).unwrap();
        let router = app(dir.path(), &Csp::default());
        (dir, router)
    }

    async fn get_path(router: &Router, path: &str) -> axum::response::Response {
        let request = Request::builder().uri(path).body(Body::empty()).unwrap();
        router.clone().oneshot(request).await.unwrap()
    }

    async fn body_text(response: axum::response::Response) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    #[tokio::test]
    async fn serves_the_index_and_files() {
        let (_dir, router) = site();
        let index = get_path(&router, "/").await;
        assert_eq!(index.status(), StatusCode::OK);
        assert!(body_text(index).await.contains("<title>q</title>"));
        let script = get_path(&router, "/app.js").await;
        assert_eq!(script.status(), StatusCode::OK);
        assert_eq!(body_text(script).await, "console.log(1)");
    }

    #[tokio::test]
    async fn a_client_route_gets_the_index_with_status_200() {
        let (_dir, router) = site();
        let response = get_path(&router, "/r/00112233445566778899aabbccddeeff").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(body_text(response).await.contains("<title>q</title>"));
    }

    #[tokio::test]
    async fn a_missing_asset_is_a_404_not_the_index() {
        let (_dir, router) = site();
        let response = get_path(&router, "/missing.js").await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert!(!body_text(response).await.contains("<title>"));
    }

    #[tokio::test]
    async fn the_health_check_answers() {
        let (_dir, router) = site();
        let response = get_path(&router, "/healthz").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body_text(response).await, "ok");
    }

    #[tokio::test]
    async fn paths_that_climb_out_of_the_root_do_not_leak_files() {
        let outer = tempfile::tempdir().unwrap();
        fs::write(outer.path().join("outside.txt"), "OUTSIDE-MARKER").unwrap();
        let root = outer.path().join("web");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("index.html"), "<title>q</title>").unwrap();
        let router = app(&root, &Csp::default());
        for path in
            ["/../outside.txt", "/%2e%2e/outside.txt", "/..%2foutside.txt", "/a/../../outside.txt"]
        {
            let response = get_path(&router, path).await;
            let text = body_text(response).await;
            assert!(!text.contains("OUTSIDE-MARKER"), "{path} leaked a file");
        }
    }

    /// A site with brotli files that are not real brotli, so tests can tell which bytes were sent.
    fn site_with_brotli() -> (tempfile::TempDir, Router) {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("index.html"), "<!doctype html><title>plain index</title>")
            .unwrap();
        fs::write(dir.path().join("index.html.br"), "PREPARED-INDEX").unwrap();
        fs::write(dir.path().join("app.js"), "console.log('plain app')").unwrap();
        fs::write(dir.path().join("app.js.br"), "PREPARED-APP").unwrap();
        fs::write(dir.path().join("small.js"), "1").unwrap();
        let router = app(dir.path(), &Csp::default());
        (dir, router)
    }

    async fn get_taking(router: &Router, path: &str, encodings: &str) -> axum::response::Response {
        let request = Request::builder()
            .uri(path)
            .header(header::ACCEPT_ENCODING, encodings)
            .body(Body::empty())
            .unwrap();
        router.clone().oneshot(request).await.unwrap()
    }

    #[tokio::test]
    async fn a_client_that_takes_brotli_gets_the_file_prepared_at_build_time() {
        let (_dir, router) = site_with_brotli();
        for encodings in ["br", "gzip, br", "gzip, deflate, br, zstd", "br;q=0.9, gzip;q=1.0"] {
            let response = get_taking(&router, "/app.js", encodings).await;
            assert_eq!(response.status(), StatusCode::OK, "{encodings}");
            assert_eq!(response.headers()[header::CONTENT_ENCODING], "br", "{encodings}");
            assert_eq!(response.headers()[header::VARY], "accept-encoding", "{encodings}");
            // The type is that of the original file.
            let kind = response.headers()[header::CONTENT_TYPE].to_str().unwrap().to_owned();
            assert!(kind.contains("javascript"), "{kind}");
            assert_eq!(body_text(response).await, "PREPARED-APP", "{encodings}");
        }
    }

    #[tokio::test]
    async fn a_client_that_does_not_take_brotli_gets_the_file_as_it_is() {
        let (_dir, router) = site_with_brotli();
        for encodings in ["", "identity", "gzip", "gzip, deflate", "br;q=0", "gzip, br;q=0"] {
            let response = get_taking(&router, "/app.js", encodings).await;
            assert_eq!(response.status(), StatusCode::OK, "{encodings}");
            assert!(response.headers().get(header::CONTENT_ENCODING).is_none(), "{encodings}");
            assert_eq!(body_text(response).await, "console.log('plain app')", "{encodings}");
        }
        // No `Accept-Encoding` header.
        let response = get_path(&router, "/app.js").await;
        assert!(response.headers().get(header::CONTENT_ENCODING).is_none());
        assert_eq!(body_text(response).await, "console.log('plain app')");
    }

    #[tokio::test]
    async fn a_file_with_nothing_prepared_is_not_touched() {
        let (_dir, router) = site_with_brotli();
        let response = get_taking(&router, "/small.js", "br").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.headers().get(header::CONTENT_ENCODING).is_none());
        assert_eq!(body_text(response).await, "1");
    }

    #[tokio::test]
    async fn the_index_of_a_client_route_is_prepared_too() {
        let (_dir, router) = site_with_brotli();
        for path in ["/", "/r/00112233445566778899aabbccddeeff"] {
            let response = get_taking(&router, path, "br").await;
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            assert_eq!(response.headers()[header::CONTENT_ENCODING], "br", "{path}");
            assert_eq!(body_text(response).await, "PREPARED-INDEX", "{path}");
            let response = get_taking(&router, path, "gzip").await;
            assert!(response.headers().get(header::CONTENT_ENCODING).is_none(), "{path}");
            assert!(body_text(response).await.contains("plain index"), "{path}");
        }
    }

    #[tokio::test]
    async fn the_prepared_file_does_not_loosen_the_headers_or_what_a_missing_file_is() {
        let (_dir, router) = site_with_brotli();
        // A missing file stays 404. An orphan brotli would be served; pairs are checked at build
        // time.
        let response = get_taking(&router, "/missing.js", "br").await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        for path in ["/", "/app.js", "/r/x", "/missing.js"] {
            let response = get_taking(&router, path, "br").await;
            let headers = response.headers();
            let csp = headers.get(header::CONTENT_SECURITY_POLICY).unwrap().to_str().unwrap();
            assert!(csp.contains("frame-ancestors 'none'"), "{path}");
            assert_eq!(headers["cross-origin-embedder-policy"], "require-corp", "{path}");
            assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff", "{path}");
        }
    }

    #[tokio::test]
    async fn every_response_carries_the_security_headers() {
        let (_dir, router) = site();
        for path in ["/", "/app.js", "/missing.js", "/r/x", "/healthz"] {
            let response = get_path(&router, path).await;
            let headers = response.headers();
            let csp = headers.get(header::CONTENT_SECURITY_POLICY).unwrap().to_str().unwrap();
            assert!(csp.contains("frame-ancestors 'none'"), "{path}");
            assert_eq!(headers["cross-origin-opener-policy"], "same-origin", "{path}");
            assert_eq!(headers["cross-origin-embedder-policy"], "require-corp", "{path}");
            assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff", "{path}");
            assert_eq!(headers[header::REFERRER_POLICY], "no-referrer", "{path}");
        }
    }

    #[test]
    fn tells_files_from_client_routes() {
        assert!(is_file_request("/app.js"));
        assert!(is_file_request("/_app/immutable/x.1.wasm"));
        assert!(!is_file_request("/"));
        assert!(!is_file_request("/r/ab12"));
        assert!(!is_file_request("/v1.2/room"));
    }
}
