//! Records a few seconds of the first display. Run under Xvfb only.
use std::time::{Duration, Instant};

fn main() {
    let secs: f64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(2.0);
    let out = std::env::temp_dir().join("snaptern-record-probe.mp4");
    let d = snaptern_capture::displays().unwrap()[0].clone();
    let t = Instant::now();
    let rec = snaptern_capture::Recorder::start(snaptern_capture::RecordConfig {
        target: if std::env::var_os("REGION").is_some() {
            snaptern_capture::RecordTarget::Region {
                display: d.id,
                x: 10,
                y: 20,
                width: 641,
                height: 361,
            }
        } else {
            snaptern_capture::RecordTarget::Display(d.id)
        },
        fps: 30,
        microphone: false,
        system_audio: false,
        show_cursor: true,
        cursor: None,
        output: out.clone(),
    })
    .unwrap();
    println!("started in {:?} ({})", t.elapsed(), rec.encoder_name());
    std::thread::sleep(Duration::from_secs_f64(secs));
    let t = Instant::now();
    println!("elapsed {:?}", rec.elapsed());
    rec.stop().unwrap();
    println!("stopped in {:?} -> {}", t.elapsed(), out.display());
}
