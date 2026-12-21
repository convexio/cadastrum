//! Embedded static Svelte 5 web explorer assets served as SPA fallback.

use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::Response;

const IMMUTABLE_CACHE: HeaderValue = HeaderValue::from_static("public, max-age=31536000, immutable");
const NO_STORE_CACHE: HeaderValue = HeaderValue::from_static("no-store");

async fn asset_cache_control(req: Request, next: Next) -> Response {
    let path = req.uri().path().to_owned();
    let mut res = next.run(req).await;
    if matches!(res.status(), StatusCode::OK | StatusCode::NOT_MODIFIED) {
        if path == "/_app/version.json" {
            res.headers_mut().insert(header::CACHE_CONTROL, NO_STORE_CACHE);
        } else if path.starts_with("/_app/immutable/") {
            res.headers_mut().insert(header::CACHE_CONTROL, IMMUTABLE_CACHE);
        }
    }
    res
}

pub fn assets_router() -> Router {
    memory_serve::load!()
        .index_file(Some("/index.html"))
        .html_cache_control(memory_serve::CacheControl::NoCache)
        .cache_control(memory_serve::CacheControl::NoCache)
        .into_router()
        .layer(middleware::from_fn(asset_cache_control))
}

#[cfg(test)]
mod tests {
    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode, header};
    use tower::ServiceExt;

    #[tokio::test]
    async fn serves_embedded_index_html_and_immutable_assets() {
        let router = super::assets_router();
        let resp = router.clone().oneshot(Request::builder().uri("/").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-cache");
        let html = String::from_utf8(to_bytes(resp.into_body(), 1 << 20).await.unwrap().to_vec()).unwrap();
        assert!(html.contains("Cadastrum"));

        for reference in html.split('"').filter(|s| s.starts_with("/_app/immutable/")) {
            let asset_resp = router.clone().oneshot(Request::builder().uri(reference).body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(asset_resp.status(), StatusCode::OK, "embedded asset missing: {reference}");
            assert_eq!(asset_resp.headers()[header::CACHE_CONTROL], "public, max-age=31536000, immutable", "{reference}");
        }
    }
}
