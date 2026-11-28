//! Records a few seconds of the first display. Run under Xvfb or the headless GNOME
//! harness only. `CURSOR=editable|baked|hidden` picks the cursor mode; the cursor track
//! is summarized after stopping.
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
        cursor: match std::env::var("CURSOR").as_deref() {
            Ok("editable") => Some(snaptern_capture::RecordCursor::Editable),
            Ok("baked") => Some(snaptern_capture::RecordCursor::Baked),
            Ok("hidden") => Some(snaptern_capture::RecordCursor::Hidden),
            _ => None,
        },
        output: out.clone(),
    })
    .unwrap();
    println!("started in {:?} ({})", t.elapsed(), rec.encoder_name());
    for w in rec.warnings() {
        println!("warning: {w}");
    }
    std::thread::sleep(Duration::from_secs_f64(secs));
    let t = Instant::now();
    println!("elapsed {:?}", rec.elapsed());
    rec.stop().unwrap();
    println!("stopped in {:?} -> {}", t.elapsed(), out.display());
    match snaptern_capture::CursorTrack::load(&snaptern_capture::cursor_track_path(&out)) {
        Ok(track) => {
            let moves = track
                .samples
                .windows(2)
                .filter(|w| (w[0].x, w[0].y) != (w[1].x, w[1].y))
                .count();
            println!(
                "cursor track: {}x{}, {} samples, {moves} moves, cursor_in_video {}, first {:?}, last {:?}",
                track.width,
                track.height,
                track.samples.len(),
                track.cursor_in_video,
                track.samples.first(),
                track.samples.last()
            );
        }
        Err(e) => println!("no cursor track: {e}"),
    }
}
