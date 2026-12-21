//! `snaptern-cli` — every Snaptern operation from the command line; see `snaptern_tools::cli`.

fn main() {
    snaptern_tools::cli::main_with(std::env::args_os().collect())
}
