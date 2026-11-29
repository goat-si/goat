fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match goat2_parity::part1_demo::main_with_args(&args) {
        Ok(true) => {}
        Ok(false) => std::process::exit(1),
        Err(e) => {
            eprintln!("goat2-parity-part1-demo: {e}");
            std::process::exit(2);
        }
    }
}
