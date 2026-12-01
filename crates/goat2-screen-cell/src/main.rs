mod isolation;
mod protocol;

fn main() {
    let mut args = std::env::args_os().skip(1);
    let result = match (args.next(), args.next()) {
        (None, _) => protocol::run(),
        (Some(arg), None) if arg == "--selftest" => protocol::selftest(),
        (Some(arg), _) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "unknown argument {:?}; expected no arguments or --selftest",
                arg.to_string_lossy()
            ),
        )),
    };
    if let Err(error) = result {
        eprintln!("screen-cell: {error}");
        std::process::exit(1);
    }
}
