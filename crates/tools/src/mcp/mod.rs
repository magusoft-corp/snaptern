//! Model Context Protocol server over stdio and the tool registry it shares with
//! `snaptern-cli` (`schema`, `mcp`).
//!
//! Each `tools/call` runs in a short-lived worker process (the same executable, started
//! with [`WORKER_ENV`]), so a panic, an abort (release builds use `panic = "abort"`) or a
//! crash in a native library becomes an `isError` result instead of killing the server, and
//! nothing a tool prints can corrupt the protocol stream.

mod server;
pub mod tools;
mod worker;

pub use server::{Runner, Server, serve_stdio};
pub use worker::run_worker_if_requested;

/// Set to a tool name to make the executable run that one tool as a worker.
pub const WORKER_ENV: &str = "SNAPTERN_MCP_WORKER";
/// Where the worker writes its `CallToolResult` JSON.
pub const RESULT_ENV: &str = "SNAPTERN_MCP_RESULT";

/// Protocol revisions this server speaks; the newest is offered to unknown clients.
pub const PROTOCOL_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
pub const DEFAULT_PROTOCOL_VERSION: &str = "2025-06-18";

pub const INSTRUCTIONS: &str = "\
Snaptern makes screenshots, annotated marketing graphics and short product videos, fully offline.

Files: every tool reads and writes files. Pass absolute paths. When `output` is omitted the file \
goes to the Snaptern output folder ($SNAPTERN_OUTPUT_DIR, else <Pictures>/Snaptern Agent) and its \
path is returned. Image results include a small PNG preview so you can check your work; look at \
it and iterate (annotate again from the original input, not from an output).

Coordinates: image pixels of the input image, origin top-left, rectangles as [x, y, width, height]. \
Instead of measuring pixels, any point or rectangle can be a text target found by OCR, e.g. \
{\"text\": \"Start free trial\"} (case-insensitive; add \"index\" for the n-th match). Run ocr_image \
first when unsure what text is visible; unresolved targets are skipped and reported in `warnings`.

Colors are #RRGGBB or #RRGGBBAA. Video times are seconds in the source video.

Recommended workflow for marketing assets:
1. Get a clean source: capture_webpage (crisp, 2x, no desktop clutter) or take_screenshot \
(list_displays / list_windows first). Use redact_sensitive before sharing real data.
2. annotate_image with one spec: a spotlight or rect on the feature, an arrow to it, at most one \
short headline (text with a background), numbered steps for flows. Fewer annotations read better.
3. Finish with a backdrop in the same spec (or beautify_image): a preset from \
list_backdrop_presets, padding 48-96, radius 12-16, shadow, and aspect \"16:9\" (web, slides), \
\"1:1\" or \"4:5\" (social).
4. compose_images for before/after or feature grids.
5. Videos: record_screen with a fixed duration (it blocks until done), then edit_video to trim, \
cut dead time and add timed overlays (callouts, arrows, blur); export mp4 for the web and gif \
(fps 10-15, size 480-720) for READMEs and chat. extract_frame makes a poster image.

Capturing what is on screen (no dialogs, nobody needs to click): list_targets, then screenshot \
or record_start / record_stop with a `target` such as `window:\"Pull request\"` or `app:chrome`. \
They go through the running Snaptern (started in the tray when needed) and return absolute paths. \
`permission_required` errors carry a one-line instruction for the user (usually `snaptern grant`); \
`denied` means the user's policy forbids that window. Then annotate, redact, export, and evidence \
to build the files for a ticket. Nothing is uploaded; humans decide what to post.";
