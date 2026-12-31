use std::process;

fn main() {
    if let Err(err) = phpup::cli::run() {
        eprintln!("error: {err:#}");
        process::exit(1);
    }
}
