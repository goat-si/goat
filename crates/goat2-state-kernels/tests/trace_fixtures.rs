//! The committed traces are what the kernels do now. After a deliberate rule change, write them again:
//! `cargo run -p goat2-state-kernels --example emit_traces -- formal/traces/positive`.
#[path = "../examples/emit_traces/scenarios.rs"]
mod scenarios;

#[test]
fn committed_traces_match_the_kernels() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../formal/traces/positive");
    for (kernel, now) in scenarios::all() {
        let file = format!("{folder}/{kernel}.ndjson");
        let committed = std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{file}: {e}"));
        // Git may check the file out with CRLF on Windows.
        for (i, (want, got)) in committed.lines().zip(now.lines()).enumerate() {
            assert_eq!(want, got, "{kernel}.ndjson line {}", i + 1);
        }
        assert_eq!(
            committed.lines().count(),
            now.lines().count(),
            "{kernel}.ndjson length"
        );
    }
}
