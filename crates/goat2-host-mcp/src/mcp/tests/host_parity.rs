//! MCP-D21: the catalog's `host` argument and the router agree. A path whose input schema has no
//! `host` must refuse one before any handler runs: a dropped `host` would run the call on this
//! machine while the agent believes it reached another one. The catalog side (`host` in the schema
//! exactly when `hostRoutable`, apart from the listed non-routing `host` arguments) is checked by
//! `node scripts/mcp-catalog-codegen.ts`.
use super::*;

#[tokio::test]
async fn paths_without_host_refuse_host_before_any_handler() {
    let (url, host) = serve().await;
    let mut silent = Vec::new();
    for e in registry() {
        let path = e["path"].as_str().unwrap();
        if e["inputSchema"]["properties"].get("host").is_some()
            || e.get("canonicalPath").unwrap_or(&e["path"]).as_str() != Some(path)
        {
            continue;
        }
        let mut args = os_example_args(path, &e["examples"][0]["args"]);
        args["host"] = json!("peer-elsewhere");
        let before = host.routes.lock().unwrap().len();
        // goat_call refuses the meta tools as its path: call them directly; they refuse an unknown
        // argument with their own message.
        let meta = matches!(path, "surface.describe" | "surface.call");
        let result = if meta {
            call(&url, "parent", e["name"].as_str().unwrap(), args).await
        } else {
            call(
                &url,
                "parent",
                "goat_call",
                json!({"path": path, "args": args}),
            )
            .await
        };
        let reached = host.routes.lock().unwrap()[before..].to_vec();
        let message = result["error"]["message"].as_str().unwrap_or("");
        let refused_host = result["error"]["reason"] == "invalid_params"
            && if meta {
                message.ends_with(" argument: host")
            } else {
                message.contains("host is not supported")
            };
        if !reached.is_empty() || !refused_host {
            silent.push(format!("{path}: reached {reached:?}, answered {result}"));
        }
    }
    assert!(
        silent.is_empty(),
        "paths whose catalog schema has no host did not refuse it:\n{}",
        silent.join("\n")
    );
}
