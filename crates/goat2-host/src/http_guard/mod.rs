//! Moved to goat2-host-kit (PART_HOT Wave 0a); `crate::http_guard::...` keeps resolving.

pub use goat2_host_kit::http_guard::*;

// These two tests read the host's log subscriber (crate::logging), which stays in goat2-host, so they
// stay here (PART_HOT section 4.4).
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    use axum::http::StatusCode;
    use axum::middleware::Next;

    #[derive(Clone, Default)]
    struct LogBuffer(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for LogBuffer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn rejected_requests_never_log_capability_tokens_or_raw_paths() {
        use tracing::instrument::WithSubscriber;

        let buffer = LogBuffer::default();
        let writer = buffer.clone();
        let subscriber = crate::logging::subscriber(
            tracing_subscriber::filter::EnvFilter::new("warn"),
            move || writer.clone(),
            false,
        );

        let dispatch = tracing::Dispatch::new(subscriber);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let guard = HttpGuard::new(HttpGuardConfig::base(Some(port), false));
        let app = axum::Router::new()
            .route("/health", axum::routing::get(|| async { "ok" }))
            .layer(axum::middleware::from_fn_with_state(guard, middleware))
            .layer(axum::middleware::from_fn(move |req, next: Next| {
                let dispatch = dispatch.clone();
                async move { next.run(req).await }.with_subscriber(dispatch)
            }));
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = reqwest::Client::new();
        let asset_resp = client
            .get(format!(
                "http://127.0.0.1:{port}/api/assets/ASSET-SECRET-TOKEN-999/private.png"
            ))
            .header("origin", "https://evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(asset_resp.status(), StatusCode::FORBIDDEN);

        let upload_resp = client
            .post(format!(
                "http://127.0.0.1:{port}/api/attachments/upload/UPLOAD-SECRET-TOKEN-888"
            ))
            .header("origin", "https://evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(upload_resp.status(), StatusCode::FORBIDDEN);

        let unknown_resp = client
            .get(format!(
                "http://127.0.0.1:{port}/secret/UNKNOWN-PATH-SECRET-777"
            ))
            .header("origin", "https://evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(unknown_resp.status(), StatusCode::FORBIDDEN);

        server.abort();
        let _ = server.await;

        let logs = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
        for secret in [
            "ASSET-SECRET-TOKEN-999",
            "UPLOAD-SECRET-TOKEN-888",
            "UNKNOWN-PATH-SECRET-777",
            "private.png",
        ] {
            assert!(
                !logs.contains(secret),
                "rejection log leaked {secret}: {logs}"
            );
        }
        for expected in [
            "http_guard rejected request",
            "/api/assets/<redacted>",
            "/api/attachments/upload/<redacted>",
            "<other>",
        ] {
            assert!(
                logs.contains(expected),
                "expected {expected} in rejection logs: {logs}"
            );
        }
    }

    #[test]
    fn dev_origin_env_overrides_are_ignored_in_release_builds_and_applied_in_debug() {
        let buffer = LogBuffer::default();
        let writer = buffer.clone();
        let subscriber = crate::logging::subscriber(
            tracing_subscriber::filter::EnvFilter::new("warn"),
            move || writer.clone(),
            false,
        );

        let mut release_cfg = HttpGuardConfig::base(Some(3873), false);
        tracing::subscriber::with_default(subscriber, || {
            release_cfg.apply_env_values(
                false,
                None,
                Some("https://evil-dev.example,http://localhost:9000"),
                Some("http://localhost:5173/app"),
                false,
            );
        });
        assert!(
            !release_cfg
                .allowed_origins
                .contains("https://evil-dev.example")
        );
        assert!(
            !release_cfg
                .allowed_origins
                .contains("http://localhost:9000")
        );
        assert!(
            !release_cfg
                .allowed_origins
                .contains("http://localhost:5173")
        );
        assert!(release_cfg.allowed_origins.contains("goat2://app"));
        assert!(release_cfg.allowed_origins.contains("goat2-dev://app"));
        assert!(release_cfg.allowed_origins.contains("goat2-nightly://app"));

        let logs = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
        assert!(logs.contains(DEV_ALLOWED_ORIGINS_ENV), "{logs}");
        assert!(logs.contains(WEB_URL_ENV), "{logs}");
        assert!(!logs.contains("evil-dev.example"), "{logs}");
        assert!(!logs.contains("localhost:5173"), "{logs}");

        let mut debug_cfg = HttpGuardConfig::base(Some(3873), false);
        debug_cfg.apply_env_values(
            true,
            None,
            Some("https://dev-preview.example,http://localhost:9000"),
            Some("http://localhost:5173/app"),
            false,
        );
        assert!(
            debug_cfg
                .allowed_origins
                .contains("https://dev-preview.example")
        );
        assert!(debug_cfg.allowed_origins.contains("http://localhost:9000"));
        assert!(debug_cfg.allowed_origins.contains("http://localhost:5173"));
    }
}
