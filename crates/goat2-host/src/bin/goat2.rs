//! `goat2`: thin CLI for inspecting and configuring a running local `goat2-host`. It runs on a thread
//! of its own with a larger stack than Windows gives the main thread ([goat2_host_cli::cli::run_main]).
//!
//! It names goat2-host-cli directly: through the goat2_host facade it would link every host crate, and the linker
//! keeps the exception tables of all of them on Linux (docs/RELEASE.md "Host binary size").

#[path = "../version.rs"]
mod version;

fn main() {
    goat2_host_kit::build_info::set(version::version());
    goat2_host_cli::cli::run_main(|| {
        goat2_host_cli::cli::run_args(std::env::args().skip(1).collect())
    })
}
