use std::process;

use console::style;

fn main() {
    if let Err(err) = phpup::cli::run() {
        eprintln!("{} {err:#}", style("error:").red().bold());
        process::exit(1);
    }
}
