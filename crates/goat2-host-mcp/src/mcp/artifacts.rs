//! Router half of the durable-artifact MCP paths (GOAT Artifacts P1-B,
//! `docs/design/artifacts-p1b.md`): argument checks and dispatch into `McpHost::dispatch_extra`.
//! The host handlers live in goat2-host-core `mcp/artifacts.rs`; lane AT's `artifact.pull` /
//! `artifact.push` are routed elsewhere.

use serde_json::Value;

use crate::api::{Caller, ErrorCode, SurfaceResult};

use super::Service;

// `ARTIFACT_PATHS`, `handles`, `validate` and the typed arguments live in goat2-host-ports (the router
// and the host both use them).
pub use goat2_host_ports::mcp::artifacts::*;

pub async fn dispatch(
    service: &Service,
    caller: &Caller,
    path: &str,
    args: Value,
) -> SurfaceResult {
    service
        .host
        .dispatch_extra(caller, path, args)
        .await
        .unwrap_or_else(|| {
            SurfaceResult::err(
                ErrorCode::Unavailable,
                "artifacts_disabled",
                "Artifacts are not turned on on this host.",
                false,
            )
        })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn plan_mode_lets_only_artifact_reads_through() {
        for path in super::ARTIFACT_PATHS {
            let entry = crate::mcp::entry(path).expect("registered");
            let read = matches!(*path, "artifact.read" | "artifact.list");
            assert_eq!(entry["effect"] == "read", read, "{path}");
            assert_eq!(
                crate::mcp::plan_mode_allows_path(path, entry),
                read,
                "{path}"
            );
        }
    }

    #[test]
    fn arguments_the_schema_cannot_say_are_refused() {
        let key = "k-1";
        for (path, args) in [
            (
                "artifact.update",
                json!({"artifactId":"a","expectedVersion":1,"clientRequestId":key}),
            ),
            (
                "artifact.update",
                json!({"artifactId":"a","expectedVersion":1,"text":"x","oldText":"y","newText":"z","clientRequestId":key}),
            ),
            (
                "artifact.update",
                json!({"artifactId":"a","expectedVersion":1,"oldText":"y","clientRequestId":key}),
            ),
            (
                "artifact.update",
                json!({"artifactId":"a","expectedVersion":1,"text":"x","path":"/work/a.html","clientRequestId":key}),
            ),
            (
                "artifact.update",
                json!({"artifactId":"a","expectedVersion":1,"path":"/work/a.html","oldText":"y","newText":"z","clientRequestId":key}),
            ),
            (
                "artifact.update",
                json!({"artifactId":"a","expectedVersion":1,"path":"","clientRequestId":key}),
            ),
            ("artifact.read", json!({"artifactId":"a","maxBytes":0})),
            ("artifact.read", json!({"artifactId":"a","maxBytes":32769})),
            ("artifact.read", json!({"artifactId":"a","startLine":0})),
            (
                "artifact.read",
                json!({"artifactId":"a","startLine":5,"endLine":4}),
            ),
            (
                "artifact.create",
                json!({"title":"t","kind":"html","text":"x","clientRequestId":"has space"}),
            ),
            (
                "artifact.create",
                json!({"title":"t","kind":"html","clientRequestId":key}),
            ),
            (
                "artifact.create",
                json!({"title":"t","kind":"html","text":"x","path":"/work/a.html","clientRequestId":key}),
            ),
            (
                "artifact.create",
                json!({"title":"t","kind":"html","path":"","clientRequestId":key}),
            ),
            (
                "artifact.create",
                json!({"title":"t","kind":"markdown","path":"/work/a.md","capabilities":{"ai":true},"clientRequestId":key}),
            ),
            (
                "artifact.delete",
                json!({"artifactId":"a","expectedVersion":1,"clientRequestId":""}),
            ),
            (
                "artifact.promote",
                json!({"path":"/x","clientRequestId":"x".repeat(129)}),
            ),
            ("artifact.promote", json!({"path":"","clientRequestId":key})),
            (
                "artifact.promote",
                json!({"path":"/x.html","capabilities":{"share":true},"clientRequestId":key}),
            ),
            ("artifact.list", json!({"bogus":1})),
        ] {
            assert!(
                matches!(super::validate(path, &args), Some(Err(_))),
                "{path} {args}"
            );
        }
        for (path, args) in [
            (
                "artifact.create",
                json!({"title":"t","kind":"html","text":"x","clientRequestId":key}),
            ),
            (
                "artifact.create",
                json!({"title":"t","kind":"html","path":"/work/a.html","capabilities":{"storage":true},"purpose":"app","clientRequestId":key}),
            ),
            (
                "artifact.update",
                json!({"artifactId":"a","expectedVersion":1,"text":"x","clientRequestId":key}),
            ),
            (
                "artifact.update",
                json!({"artifactId":"a","expectedVersion":1,"path":"/work/a.html","clientRequestId":key}),
            ),
            (
                "artifact.update",
                json!({"artifactId":"a","expectedVersion":1,"oldText":"y","newText":"","clientRequestId":key}),
            ),
            (
                "artifact.promote",
                json!({"path":"/work/a.html","capabilities":{"storage":true},"purpose":"app","clientRequestId":key}),
            ),
            (
                "artifact.read",
                json!({"artifactId":"a","startLine":2,"endLine":2,"maxBytes":32768}),
            ),
            ("artifact.list", json!({})),
        ] {
            assert_eq!(super::validate(path, &args), Some(Ok(())), "{path} {args}");
        }
        assert_eq!(super::validate("artifact.pull", &json!({})), None);
    }
}
