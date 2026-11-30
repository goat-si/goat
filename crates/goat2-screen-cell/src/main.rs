mod isolation;
mod protocol;

fn main() {
    if let Err(error) = protocol::run() {
        eprintln!("screen-cell: {error}");
        std::process::exit(1);
    }
}
