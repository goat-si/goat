//! Turns on the TypeScript and JSON Schema derives of goat2-usage's types for `usage_schema` (src/lib.rs).

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(goat2_contract_schema)");
    println!("cargo::rustc-cfg=goat2_contract_schema");
}
