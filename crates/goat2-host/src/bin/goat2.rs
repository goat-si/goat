//! `goat2`: thin CLI for inspecting and configuring a running local `goat2-host`. It runs on a thread
//! of its own with a larger stack than Windows gives the main thread ([goat2_host::cli::run_main]).

fn main() {
    goat2_host::cli::run_main(goat2_host::server::run_cli_from_env)
}
