fn main() {
    if let Err(error) = parseforest::protocol::run_stdio() {
        eprintln!("parseforest: {error}");
        std::process::exit(1);
    }
}
