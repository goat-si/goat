//! Layer and isolation invariants for `MOD-ACP-SPLIT`.
//!
//! Parses workspace `Cargo.toml` manifests directly in Rust (no Python shell-out, safe across
//! Linux, macOS, and Windows) to prove:
//! 1. Every workspace crate declares `[package.metadata.goat2] layer` with 0 layer violations.
//! 2. The workspace crate dependency graph (including mutual `same_layer_deps`) has 0 cycles.
//! 3. `goat2-engine-acp` is layer 0 and is the ONLY workspace crate depending on
//!    `agent-client-protocol`.
//! 4. `goat2-host-core` has NO normal `[dependencies]` entry on `goat2-engine-acp`.
//! 5. `goat2-engine-acp` exposes clean `protocol` and `runtime` facade namespaces.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use toml::Value;

#[derive(Debug)]
struct CrateManifest {
    name: String,
    layer: Option<i64>,
    same_layer_deps: BTreeSet<String>,
    normal_deps: BTreeSet<String>,
    all_deps: Vec<(String, &'static str)>,
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root two levels above goat2-engine-acp")
        .to_path_buf()
}

fn collect_table_deps(
    doc: &Value,
    workspace_deps: &toml::map::Map<String, Value>,
    out_normal: &mut BTreeSet<String>,
    out_all: &mut Vec<(String, &'static str)>,
) {
    let tables = [
        ("dependencies", "normal"),
        ("dev-dependencies", "dev"),
        ("build-dependencies", "build"),
    ];
    for (table_name, kind) in tables {
        let Some(table) = doc.get(table_name).and_then(Value::as_table) else {
            continue;
        };
        for (key, spec) in table {
            let resolved_spec = if spec
                .as_table()
                .and_then(|t| t.get("workspace"))
                .and_then(Value::as_bool)
                == Some(true)
            {
                workspace_deps.get(key)
            } else {
                Some(spec)
            };
            let pkg_name = resolved_spec
                .and_then(Value::as_table)
                .and_then(|t| t.get("package"))
                .and_then(Value::as_str)
                .unwrap_or(key.as_str())
                .to_owned();
            if kind == "normal" {
                out_normal.insert(pkg_name.clone());
            }
            out_all.push((pkg_name, kind));
        }
    }
}

fn load_workspace_crates(root: &Path) -> BTreeMap<String, CrateManifest> {
    let root_toml_str = fs::read_to_string(root.join("Cargo.toml")).expect("read root Cargo.toml");
    let root_doc: Value = toml::from_str(&root_toml_str).expect("parse root Cargo.toml");
    let workspace_deps = root_doc
        .get("workspace")
        .and_then(|w| w.get("dependencies"))
        .and_then(Value::as_table)
        .cloned()
        .unwrap_or_default();

    let mut manifests = BTreeMap::new();
    let crates_dir = root.join("crates");
    for entry in fs::read_dir(&crates_dir).expect("read crates/") {
        let entry = entry.expect("dir entry");
        let manifest_path = entry.path().join("Cargo.toml");
        if !manifest_path.is_file() {
            continue;
        }
        let raw = fs::read_to_string(&manifest_path).expect("read crate Cargo.toml");
        let doc: Value = toml::from_str(&raw).expect("parse crate Cargo.toml");
        let pkg = doc
            .get("package")
            .and_then(Value::as_table)
            .expect("package table");
        let name = pkg
            .get("name")
            .and_then(Value::as_str)
            .expect("package name")
            .to_owned();
        let goat2 = pkg
            .get("metadata")
            .and_then(|m| m.get("goat2"))
            .and_then(Value::as_table);
        let layer = goat2
            .and_then(|g| g.get("layer"))
            .and_then(Value::as_integer);
        let same_layer_deps = goat2
            .and_then(|g| g.get("same_layer_deps"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();

        let mut normal_deps = BTreeSet::new();
        let mut all_deps = Vec::new();
        collect_table_deps(&doc, &workspace_deps, &mut normal_deps, &mut all_deps);
        if let Some(targets) = doc.get("target").and_then(Value::as_table) {
            for target_doc in targets.values() {
                collect_table_deps(target_doc, &workspace_deps, &mut normal_deps, &mut all_deps);
            }
        }

        manifests.insert(
            name.clone(),
            CrateManifest {
                name,
                layer,
                same_layer_deps,
                normal_deps,
                all_deps,
            },
        );
    }
    manifests
}

#[test]
fn acp_crate_isolation_and_workspace_layer_invariants() {
    let root = workspace_root();
    let crates = load_workspace_crates(&root);
    assert!(!crates.is_empty(), "expected workspace crates");

    // 1. Every crate has a valid layer and zero layer violations (mirrors scripts/check-layers.py).
    let mut violations = Vec::new();
    for m in crates.values() {
        let Some(layer) = m.layer else {
            violations.push(format!(
                "{} is missing [package.metadata.goat2] layer",
                m.name
            ));
            continue;
        };
        for (dep, kind) in &m.all_deps {
            let Some(dep_manifest) = crates.get(dep) else {
                continue;
            };
            let Some(dep_layer) = dep_manifest.layer else {
                continue;
            };
            if dep_layer > layer {
                violations.push(format!(
                    "{} (L{layer}) depends ({kind}) on {dep} (L{dep_layer})",
                    m.name
                ));
            } else if dep_layer == layer && !m.same_layer_deps.contains(dep) {
                violations.push(format!(
                    "{} (L{layer}) depends ({kind}) on same-layer {dep} without same_layer_deps",
                    m.name
                ));
            }
        }
        for listed in &m.same_layer_deps {
            let dep_layer = crates.get(listed).and_then(|c| c.layer);
            if dep_layer != Some(layer) {
                violations.push(format!(
                    "{} (L{layer}) lists {listed} in same_layer_deps but its layer is {dep_layer:?}",
                    m.name
                ));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "layer violations detected:\n{}",
        violations.join("\n")
    );

    // 2. Zero circular dependencies across the normal workspace crate graph (including same-layer).
    let mut visited = BTreeSet::new();
    let mut stack = BTreeSet::new();
    fn dfs_cycle(
        node: &str,
        crates: &BTreeMap<String, CrateManifest>,
        visited: &mut BTreeSet<String>,
        stack: &mut BTreeSet<String>,
        path: &mut Vec<String>,
    ) -> Option<Vec<String>> {
        if stack.contains(node) {
            let mut cycle = path.clone();
            cycle.push(node.to_owned());
            return Some(cycle);
        }
        if visited.contains(node) {
            return None;
        }
        visited.insert(node.to_owned());
        stack.insert(node.to_owned());
        path.push(node.to_owned());
        if let Some(m) = crates.get(node) {
            for dep in &m.normal_deps {
                if crates.contains_key(dep)
                    && let Some(cycle) = dfs_cycle(dep, crates, visited, stack, path)
                {
                    return Some(cycle);
                }
            }
        }
        path.pop();
        stack.remove(node);
        None
    }
    for name in crates.keys() {
        let mut path = Vec::new();
        if let Some(cycle) = dfs_cycle(name, &crates, &mut visited, &mut stack, &mut path) {
            panic!(
                "circular workspace dependency detected: {}",
                cycle.join(" -> ")
            );
        }
    }

    // 3. `goat2-engine-acp` is L0 and exclusively owns `agent-client-protocol`.
    let acp = crates
        .get("goat2-engine-acp")
        .expect("goat2-engine-acp manifest");
    assert_eq!(acp.layer, Some(0), "goat2-engine-acp must be layer 0");
    let acp_proto_users: Vec<&str> = crates
        .values()
        .filter(|m| m.all_deps.iter().any(|(d, _)| d == "agent-client-protocol"))
        .map(|m| m.name.as_str())
        .collect();
    assert_eq!(
        acp_proto_users,
        vec!["goat2-engine-acp"],
        "agent-client-protocol must be isolated exclusively to goat2-engine-acp"
    );

    // 4. `goat2-host-core` must NOT directly depend on `goat2-engine-acp` in production `[dependencies]`.
    let host_core = crates
        .get("goat2-host-core")
        .expect("goat2-host-core manifest");
    assert!(
        !host_core.normal_deps.contains("goat2-engine-acp"),
        "goat2-host-core must not depend directly on goat2-engine-acp in [dependencies]; route through goat2-host-engines"
    );

    // 5. `goat2-host-mcp-dispatch` must not carry a dead dev-dep on `goat2-engine-acp`.
    let mcp_dispatch = crates
        .get("goat2-host-mcp-dispatch")
        .expect("goat2-host-mcp-dispatch manifest");
    assert!(
        !mcp_dispatch
            .all_deps
            .iter()
            .any(|(d, _)| d == "goat2-engine-acp"),
        "goat2-host-mcp-dispatch should not depend on goat2-engine-acp"
    );
}

#[test]
fn acp_protocol_and_runtime_facades_are_exposed() {
    // Compile-time proof that `goat2_engine_acp::protocol` and `goat2_engine_acp::runtime`
    // cleanly re-export protocol vs runtime concerns without breaking root module paths.
    let _wire_setup = goat2_engine_acp::protocol::wire::SessionSetup::default();
    let _bridge_type: Option<goat2_engine_acp::protocol::mcp::McpBridgeCommand> = None;
    let _factory_type: Option<goat2_engine_acp::runtime::engine::AcpEngineFactory> = None;
    let _probe_cfg = goat2_engine_acp::runtime::probe::ProbeConfig::default();
    let _reg_settings = goat2_engine_acp::runtime::registry::RegistrySettings::default();
}
