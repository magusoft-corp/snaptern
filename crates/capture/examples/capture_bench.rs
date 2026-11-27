//! Measures screenshot latency. Run under Xvfb only, e.g.
//! `env -u WAYLAND_DISPLAY xvfb-run -a -s "-screen 0 3840x2160x24" cargo run --release -p snaptern-capture --example capture_bench`
use std::time::Instant;

fn main() {
    let n: u32 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(20);
    let first = Instant::now();
    let shots = snaptern_capture::capture_all_displays().expect("capture");
    println!("first capture: {:?}", first.elapsed());
    for s in &shots {
        println!(
            "display {} {:?} -> {}x{}",
            s.info.id,
            s.info.name,
            s.image.width(),
            s.image.height()
        );
    }
    let mut times = Vec::new();
    for _ in 0..n {
        let t = Instant::now();
        snaptern_capture::capture_all_displays().expect("capture");
        times.push(t.elapsed());
    }
    times.sort();
    println!(
        "median {:?}  min {:?}  max {:?}",
        times[times.len() / 2],
        times[0],
        times[times.len() - 1]
    );
}
