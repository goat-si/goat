//! The mesh-30 fake host, CPU sampler and gate (docs/parity/mesh-30.md).
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match goat2_parity::mesh30::main_with_args(&args) {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("goat2-parity-mesh-host: {e}");
            std::process::exit(2);
        }
    }
}
