//! Links between threads as a graph (moved from goat2-host-core `actor/private_output.rs`).

/// Every thread with the threads a link joins it to, both ways.
pub fn adjacency(links: Vec<(String, String)>) -> std::collections::HashMap<String, Vec<String>> {
    let mut near: std::collections::HashMap<String, Vec<String>> = Default::default();
    for (a, b) in links {
        near.entry(a.clone()).or_default().push(b.clone());
        near.entry(b).or_default().push(a);
    }
    near
}

/// The threads reachable from `seed` over `near`, without `seed`.
pub fn connected_component(
    seed: &str,
    near: &std::collections::HashMap<String, Vec<String>>,
) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::from([seed.to_owned()]);
    let mut open = vec![seed.to_owned()];
    let mut others = Vec::new();
    while let Some(current) = open.pop() {
        if let Some(neighbors) = near.get(&current) {
            for next in neighbors {
                if seen.insert(next.clone()) {
                    others.push(next.clone());
                    open.push(next.clone());
                }
            }
        }
    }
    others
}

/// Adds to `out` each id in `known` that `value` names as a whole string, except `except`.
pub fn collect_known_thread_ids(
    value: &serde_json::Value,
    except: &str,
    known: &std::collections::BTreeSet<String>,
    out: &mut std::collections::BTreeSet<String>,
) {
    match value {
        serde_json::Value::String(text) if text != except && known.contains(text) => {
            out.insert(text.clone());
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_known_thread_ids(item, except, known, out);
            }
        }
        serde_json::Value::Object(fields) => {
            for item in fields.values() {
                collect_known_thread_ids(item, except, known, out);
            }
        }
        _ => {}
    }
}
