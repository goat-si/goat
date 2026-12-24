//! Writes one NDJSON trace per kernel: `cargo run -p goat2-state-kernels --example emit_traces -- <folder>`.
mod scenarios;

fn main() -> std::io::Result<()> {
    let folder = std::env::args_os()
        .nth(1)
        .ok_or_else(|| std::io::Error::other("usage: emit_traces <folder>"))?;
    let folder = std::path::PathBuf::from(folder);
    std::fs::create_dir_all(&folder)?;
    for (kernel, text) in scenarios::all() {
        std::fs::write(folder.join(format!("{kernel}.ndjson")), text)?;
    }
    Ok(())
}
