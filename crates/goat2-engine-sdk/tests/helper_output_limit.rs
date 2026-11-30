//! The engine helper's tool-output bound (apps/engine-helper/src/items.ts) is the store's read
//! bound, goat2_contracts::limits::TOOL_OUTPUT_READ_MAX_BYTES: the helper is TypeScript and cannot
//! import it, so this test keeps the two equal.
use std::path::Path;

#[test]
fn helper_tool_output_bound_is_the_store_read_bound() {
    let items = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/engine-helper/src/items.ts");
    let source = std::fs::read_to_string(&items).expect("read apps/engine-helper/src/items.ts");
    let line = source
        .lines()
        .find_map(|line| line.strip_prefix("export const TOOL_OUTPUT_READ_MAX_BYTES = "))
        .expect("items.ts declares TOOL_OUTPUT_READ_MAX_BYTES");
    let value: usize = line
        .trim_end_matches(';')
        .split('*')
        .map(|factor| {
            factor
                .trim()
                .parse::<usize>()
                .expect("a product of integers")
        })
        .product();
    assert_eq!(value, goat2_contracts::limits::TOOL_OUTPUT_READ_MAX_BYTES);
}
