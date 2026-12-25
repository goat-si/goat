//! B-13 owner requirement: no GOAT catalog tool that writes, destroys or touches security ever
//! resolves to OpenAI `strict: false`, under every route and provider preference, by its
//! model-visible name, its path or its aliases. Only `effect: "read"` tools may follow the
//! provider's preference.

use goat2_engine_api::tool_schema_strict::{
    ToolSchemaStrictRoute, ToolStrictIdentity, is_strict_protected, resolve_openai_tool_strict,
};
use goat2_host_mcp_catalog::catalog::{SOURCES, load};
use serde_json::Value;

fn routes() -> Vec<ToolSchemaStrictRoute> {
    let mut all = Vec::new();
    for supports_strict_mode in [None, Some(false), Some(true)] {
        for host_argument_validation_wired in [false, true] {
            for permission_mediation_wired in [false, true] {
                for tool_schema_strict in [None, Some(false), Some(true)] {
                    all.push(ToolSchemaStrictRoute {
                        supports_strict_mode,
                        host_argument_validation_wired,
                        permission_mediation_wired,
                        tool_schema_strict,
                    });
                }
            }
        }
    }
    all
}

/// Every name the model may see for an entry: its name, `goat_<path>`, its path and aliases.
fn names(entry: &Value) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(path) = entry.get("path").and_then(Value::as_str) {
        names.push(path.to_owned());
        names.push(format!("goat_{}", path.replace('.', "_")));
    }
    if let Some(name) = entry.get("name").and_then(Value::as_str) {
        names.push(name.to_owned());
    }
    if let Some(aliases) = entry.get("aliases").and_then(Value::as_array) {
        names.extend(aliases.iter().filter_map(Value::as_str).map(str::to_owned));
    }
    names
}

#[test]
fn no_catalog_tool_that_is_not_read_only_gets_strict_false() {
    let entries = load(SOURCES).expect("the embedded catalog loads");
    let (mut read, mut guarded, mut destructive) = (0, 0, 0);
    for entry in &entries {
        let effect = entry.get("effect").and_then(Value::as_str);
        if effect == Some("destructive") {
            destructive += 1;
        }
        for name in names(entry) {
            let tool = ToolStrictIdentity::from_catalog_effect(&name, effect);
            if effect == Some("read") {
                read += 1;
                continue;
            }
            guarded += 1;
            assert!(is_strict_protected(&tool), "{name} ({effect:?})");
            for route in routes() {
                assert_ne!(
                    resolve_openai_tool_strict(&route, &tool),
                    Some(false),
                    "{name} ({effect:?}) on {route:?}"
                );
            }
        }
    }
    assert!(destructive > 0 && guarded > 0 && read > 0);
}

#[test]
fn the_named_destructive_and_security_tools_stay_strict() {
    let entries = load(SOURCES).expect("the embedded catalog loads");
    let verified_loose = ToolSchemaStrictRoute {
        supports_strict_mode: Some(true),
        host_argument_validation_wired: true,
        permission_mediation_wired: true,
        tool_schema_strict: Some(false),
    };
    for path in [
        "memory.forget",
        "storage.clean",
        "machine.trust",
        "handoff.create",
        "pull_request.action",
        "thread.delete",
        "thread.delete_finished",
        "artifact.delete",
        "decision.request",
    ] {
        let Some(entry) = entries
            .iter()
            .find(|e| e.get("path").and_then(Value::as_str) == Some(path))
        else {
            continue;
        };
        let effect = entry.get("effect").and_then(Value::as_str);
        for name in names(entry) {
            let tool = ToolStrictIdentity::from_catalog_effect(&name, effect);
            assert_eq!(
                resolve_openai_tool_strict(&verified_loose, &tool),
                Some(true),
                "{name} ({effect:?})"
            );
        }
    }
    // The paths the owner named are in the catalog, so the loop above checked them.
    for path in ["memory.forget", "handoff.create", "pull_request.action"] {
        assert!(
            entries
                .iter()
                .any(|e| e.get("path").and_then(Value::as_str) == Some(path)),
            "{path} is a catalog path"
        );
    }
}
