mod isolation;
mod protocol;

const HELP: &str = "\
Usage: goat2-screen-cell [--selftest]

GOAT 2's per-thread screen cell (goat_screen_run): goat2-host starts it and speaks its protocol on stdin/stdout.

Options:
      --selftest  Check the cell's isolation and exit
  -h, --help      Print this help
  -V, --version   Print the version
";

/// The release stamp, as goat2-host's `server::version()`: GOAT2_BUILD_VERSION when a release build set it, else the
/// crate version plus GOAT2_BUILD_COMMIT's first 12 characters when set.
fn version() -> String {
    if let Some(ver) = option_env!("GOAT2_BUILD_VERSION")
        && !ver.is_empty()
    {
        return ver.to_owned();
    }
    let base = env!("CARGO_PKG_VERSION");
    match option_env!("GOAT2_BUILD_COMMIT") {
        Some(commit) if !commit.is_empty() => format!("{base}+{}", &commit[..commit.len().min(12)]),
        _ => base.to_owned(),
    }
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let result = match (args.next(), args.next()) {
        (None, _) => protocol::run(),
        (Some(arg), None) if arg == "--selftest" => protocol::selftest(),
        (Some(arg), None) if arg == "--help" || arg == "-h" => {
            print!("{HELP}");
            Ok(())
        }
        (Some(arg), None) if arg == "--version" || arg == "-V" => {
            println!("goat2-screen-cell {}", version());
            Ok(())
        }
        (Some(arg), _) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "unknown argument {:?}; expected no arguments, --selftest, --help or --version",
                arg.to_string_lossy()
            ),
        )),
    };
    if let Err(error) = result {
        eprintln!("screen-cell: {error}");
        std::process::exit(1);
    }
}
