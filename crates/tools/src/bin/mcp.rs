//! `snaptern-mcp` — Model Context Protocol server over stdio (CLI/MCP agent).
//!
//! stdout carries only protocol messages; logs go to stderr.

fn main() {
    snaptern_media::image_codec::register_image_hooks();
    snaptern_tools::mcp::run_worker_if_requested();
    if let Some(arg) = std::env::args().nth(1) {
        match arg.as_str() {
            "--version" | "-V" => {
                println!("snaptern-mcp {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--help" | "-h" => {
                println!(
                    "snaptern-mcp {}\nSnaptern Model Context Protocol server (stdio).\n\n\
                     Usage: snaptern-mcp\n\n\
                     Register it with your AI agents: snaptern mcp install\n\
                     Outputs go to $SNAPTERN_OUTPUT_DIR (default: <Pictures>/Snaptern Agent).",
                    env!("CARGO_PKG_VERSION")
                );
                return;
            }
            _ => {
                // `--expect VERSION`, `install …`: the same as `snaptern mcp …`.
                let args: Vec<String> = std::iter::once("mcp".to_string())
                    .chain(std::env::args().skip(1))
                    .collect();
                std::process::exit(snaptern_tools::agent::cli::run(&args));
            }
        }
    }
    if let Err(e) = snaptern_tools::mcp::serve_stdio() {
        eprintln!("snaptern-mcp: {e:#}");
        std::process::exit(1);
    }
}
