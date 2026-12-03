//! `goat2`: thin CLI for inspecting and configuring a running local `goat2-host`.

fn main() {
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("goat2: failed to initialize runtime: {err}");
            std::process::exit(goat2_host::cli::EXIT_ERROR);
        }
    };
    let output = rt.block_on(goat2_host::server::run_cli_from_env());
    if !output.stdout.is_empty() {
        println!("{}", output.stdout);
    }
    if !output.stderr.is_empty() {
        eprintln!("{}", output.stderr);
    }
    std::process::exit(output.exit_code);
}
