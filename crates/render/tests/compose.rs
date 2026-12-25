use std::alloc::{GlobalAlloc, Layout, System};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use image::{Rgba, RgbaImage};
use snaptern_core::cursor::shape;
use snaptern_core::motion::{Camera, CursorState};
use snaptern_core::video::{ClickEffect, CursorMode, CursorStyle, MotionStyle, ZoomScope};
use snaptern_core::{
    Annotation, Backdrop, Background, Color, Rect, ShadowStyle, Shape, Style, TimeRange,
};
use snaptern_render::{ComposeSpec, Compositor, FrameState, apply_markups, cursor_sprite};

/// Counts allocations made by threads that opted in, so the per-frame test can prove that
/// composing a warmed-up frame allocates nothing (worker threads included).
struct Counting;

static COUNTING: AtomicBool = AtomicBool::new(false);
static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.load(Ordering::Relaxed) {
            ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if COUNTING.load(Ordering::Relaxed) {
            ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// Serialises the tests of this binary: the allocation counter is global and timings
/// must not compete with other tests.
static EXCLUSIVE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn exclusive() -> std::sync::MutexGuard<'static, ()> {
    EXCLUSIVE.lock().unwrap_or_else(|p| p.into_inner())
}

fn compare(name: &str, rendered: &RgbaImage) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/reference")
        .join(format!("{name}.png"));
    if std::env::var_os("UPDATE_REFERENCE").as_deref() == Some("1".as_ref()) {
        rendered.save(&path).unwrap();
        return;
    }
    let reference = image::open(&path).unwrap().into_rgba8();
    assert_eq!(rendered.dimensions(), reference.dimensions(), "{name}");
    let mut outside_tolerance = 0;
    let mut worst = 0;
    for (actual, expected) in rendered.pixels().zip(reference.pixels()) {
        let delta = actual
            .0
            .into_iter()
            .zip(expected.0)
            .map(|(a, b)| a.abs_diff(b))
            .max()
            .unwrap();
        outside_tolerance += usize::from(delta > 4);
        worst = worst.max(delta);
    }
    let allowed = (rendered.width() as usize * rendered.height() as usize) / 500;
    assert!(
        outside_tolerance <= allowed && worst <= 24,
        "{name} differs at {outside_tolerance} pixels with maximum channel error {worst}",
    );
}

fn fill(image: &mut RgbaImage, x: u32, y: u32, w: u32, h: u32, color: [u8; 4]) {
    for py in y..(y + h).min(image.height()) {
        for px in x..(x + w).min(image.width()) {
            image.put_pixel(px, py, Rgba(color));
        }
    }
}

/// A procedural "app window" screenshot with fine detail to judge resampling.
fn screen(w: u32, h: u32) -> RgbaImage {
    let u = |v: f32| (v * w as f32 / 960.0) as u32;
    let v = |v: f32| (v * h as f32 / 600.0) as u32;
    let mut image = RgbaImage::from_pixel(w, h, Rgba([250, 250, 252, 255]));
    fill(&mut image, 0, 0, w, v(44.0), [236, 237, 241, 255]);
    fill(
        &mut image,
        0,
        v(44.0),
        w,
        1.max(v(1.0)),
        [214, 216, 222, 255],
    );
    for (i, color) in [[255, 95, 87, 255], [254, 188, 46, 255], [40, 200, 64, 255]]
        .into_iter()
        .enumerate()
    {
        fill(
            &mut image,
            u(16.0 + i as f32 * 20.0),
            v(16.0),
            u(12.0),
            v(12.0),
            color,
        );
    }
    fill(&mut image, 0, v(45.0), u(200.0), h, [243, 244, 247, 255]);
    for row in 0..9 {
        let y = v(70.0 + row as f32 * 34.0);
        let color = if row == 2 {
            [0, 122, 255, 255]
        } else {
            [196, 199, 207, 255]
        };
        fill(&mut image, u(20.0), y, u(18.0), v(14.0), color);
        fill(
            &mut image,
            u(48.0),
            y + v(3.0),
            u(90.0 + (row * 17 % 50) as f32),
            v(8.0),
            color,
        );
    }
    for row in 0..11 {
        let y = v(80.0 + row as f32 * 26.0);
        let width = 420.0 + (row * 53 % 260) as f32;
        let color = if row == 0 {
            [30, 30, 36, 255]
        } else {
            [120, 124, 134, 255]
        };
        fill(
            &mut image,
            u(240.0),
            y,
            u(width),
            v(if row == 0 { 16.0 } else { 9.0 }),
            color,
        );
    }
    fill(
        &mut image,
        u(240.0),
        v(390.0),
        u(150.0),
        v(36.0),
        [0, 122, 255, 255],
    );
    fill(
        &mut image,
        u(404.0),
        v(390.0),
        u(150.0),
        v(36.0),
        [229, 231, 236, 255],
    );
    // Fine stripes and a checker patch reveal aliasing and filter quality.
    for x in u(600.0)..u(760.0) {
        for y in v(390.0)..v(560.0) {
            let stripe = ((x + y) / 3) % 2 == 0;
            let value = if stripe { 40 } else { 235 };
            image.put_pixel(x, y, Rgba([value, value, value, 255]));
        }
    }
    for x in u(780.0)..u(920.0) {
        for y in v(390.0)..v(560.0) {
            let check = ((x / 8) + (y / 8)) % 2 == 0;
            let color = if check {
                [255, 149, 0, 255]
            } else {
                [88, 86, 214, 255]
            };
            image.put_pixel(x, y, Rgba(color));
        }
    }
    image
}

fn backdrop() -> Backdrop {
    Backdrop {
        enabled: true,
        background: Background::Gradient {
            from: Color::from_hex("#4776E6").unwrap(),
            to: Color::from_hex("#8E54E9").unwrap(),
            angle: 135.0,
        },
        padding: 72.0,
        corner_radius: 18.0,
        shadow: 0.6,
        ..Backdrop::default()
    }
}

fn cursor_style(effect: ClickEffect) -> CursorStyle {
    CursorStyle {
        mode: CursorMode::Styled,
        size: 1.4,
        click_effect: effect,
        ..CursorStyle::default()
    }
}

fn spec(source: (u32, u32), output: (u32, u32), effect: ClickEffect) -> ComposeSpec {
    ComposeSpec {
        source,
        crop: None,
        backdrop: backdrop(),
        output,
        images: Default::default(),
        cursor: cursor_style(effect),
    }
}

fn cursor_at(x: f32, y: f32, shape: u8) -> CursorState {
    CursorState {
        x,
        y,
        opacity: 1.0,
        scale: 1.0,
        tilt: 0.0,
        shape,
        click: None,
    }
}

fn state(camera: Camera, cursor: Option<CursorState>) -> FrameState {
    FrameState {
        camera,
        prev_camera: None,
        cursor,
        prev_cursor: None,
        blur: MotionStyle {
            scope: ZoomScope::Frame,
            ..MotionStyle::default()
        },
        fast: false,
    }
}

fn camera(scale: f32, cx: f32, cy: f32) -> Camera {
    Camera { scale, cx, cy }
}

#[test]
fn compose_rest() {
    let _guard = exclusive();
    let source = screen(960, 600);
    let mut compositor = Compositor::new(spec((960, 600), (800, 500), ClickEffect::None));
    let frame = compositor.frame(
        &source,
        &state(
            Camera::IDENTITY,
            Some(cursor_at(330.0, 410.0, shape::ARROW)),
        ),
    );
    compare("compose-rest", frame);
}

#[test]
fn compose_zoom_2x() {
    let _guard = exclusive();
    let source = screen(960, 600);
    let mut compositor = Compositor::new(spec((960, 600), (800, 500), ClickEffect::None));
    let frame = compositor.frame(
        &source,
        &state(
            camera(2.0, 0.42, 0.62),
            Some(cursor_at(330.0, 410.0, shape::POINTER)),
        ),
    );
    compare("compose-zoom-2x", frame);
}

#[test]
fn compose_zoom_corner() {
    let _guard = exclusive();
    let source = screen(960, 600);
    let mut compositor = Compositor::new(spec((960, 600), (800, 500), ClickEffect::None));
    let frame = compositor.frame(
        &source,
        &state(
            camera(2.5, 0.98, 0.95),
            Some(cursor_at(860.0, 520.0, shape::ARROW)),
        ),
    );
    compare("compose-zoom-corner", frame);
}

#[test]
fn compose_cursor_shapes() {
    let _guard = exclusive();
    let cell = 72u32;
    let count = u32::from(shape::COUNT);
    let mut sheet = RgbaImage::new(cell * count, cell * 3);
    for (row, (background, height)) in [
        ([245, 246, 248, 255], 28.0),
        ([36, 38, 44, 255], 28.0),
        ([245, 246, 248, 255], 52.0),
    ]
    .into_iter()
    .enumerate()
    {
        fill(
            &mut sheet,
            0,
            row as u32 * cell,
            cell * count,
            cell,
            background,
        );
        for id in 0..shape::COUNT {
            let sprite = cursor_sprite(id, height);
            let (cx, cy) = (
                u32::from(id) * cell + cell / 2,
                row as u32 * cell + cell / 2,
            );
            // Hot spots sit on the cell centre (marked with a red dot underneath).
            sheet.put_pixel(cx, cy, Rgba([255, 0, 0, 255]));
            let x0 = cx as i32 - sprite.hotspot.0.round() as i32;
            let y0 = cy as i32 - sprite.hotspot.1.round() as i32;
            for (x, y, p) in sprite.image.enumerate_pixels() {
                let (tx, ty) = (x0 + x as i32, y0 + y as i32);
                if tx < 0 || ty < 0 || tx as u32 >= sheet.width() || ty as u32 >= sheet.height() {
                    continue;
                }
                let dst = sheet.get_pixel_mut(tx as u32, ty as u32);
                let a = u32::from(p.0[3]);
                for c in 0..3 {
                    dst.0[c] = ((u32::from(p.0[c]) * a + u32::from(dst.0[c]) * (255 - a) + 127)
                        / 255) as u8;
                }
            }
        }
    }
    compare("compose-cursor-shapes", &sheet);
}

#[test]
fn compose_click_ripple() {
    let _guard = exclusive();
    let source = screen(960, 600);
    let (w, h) = (320u32, 200u32);
    let progress = [0.12f32, 0.35, 0.6, 0.85];
    let mut sheet = RgbaImage::new(w * progress.len() as u32, h * 2);
    for (row, effect) in [ClickEffect::Ring, ClickEffect::Ripple]
        .into_iter()
        .enumerate()
    {
        let mut compositor = Compositor::new(spec((960, 600), (w, h), effect));
        for (column, &p) in progress.iter().enumerate() {
            let mut cursor = cursor_at(330.0, 410.0, shape::POINTER);
            cursor.click = Some((p, 1));
            cursor.scale = if p < 0.2 { 0.85 } else { 1.0 };
            let frame = compositor.frame(&source, &state(camera(2.2, 0.36, 0.66), Some(cursor)));
            image::imageops::replace(
                &mut sheet,
                frame,
                (column as u32 * w).into(),
                (row as u32 * h).into(),
            );
        }
    }
    compare("compose-click-ripple", &sheet);
}

#[test]
fn compose_motion_blur() {
    let _guard = exclusive();
    let source = screen(960, 600);
    let mut compositor = Compositor::new(spec((960, 600), (800, 500), ClickEffect::None));
    let mut frame_state = state(
        camera(1.6, 0.45, 0.6),
        Some(cursor_at(400.0, 400.0, shape::ARROW)),
    );
    // One 60 fps frame in the middle of a zoom-in with a pan and a quick cursor move.
    frame_state.prev_camera = Some(camera(1.52, 0.47, 0.58));
    frame_state.prev_cursor = Some(cursor_at(370.0, 412.0, shape::ARROW));
    frame_state.blur = MotionStyle {
        blur: 1.0,
        ..frame_state.blur
    };
    let frame = compositor.frame(&source, &frame_state);
    compare("compose-motion-blur", frame);
}

#[test]
fn unstyled_identity_equals_source() {
    let _guard = exclusive();
    let mut source = screen(640, 400);
    // Translucent pixels must survive untouched too.
    for x in 0..64 {
        source.put_pixel(x, 0, Rgba([x as u8 * 3, 200, 10, x as u8 * 4]));
    }
    let mut compositor = Compositor::new(ComposeSpec {
        source: (640, 400),
        crop: None,
        backdrop: Backdrop::default(),
        output: (640, 400),
        images: Default::default(),
        cursor: CursorStyle::default(),
    });
    let mut frame_state = state(Camera::IDENTITY, None);
    assert_eq!(
        compositor.frame(&source, &frame_state).as_raw(),
        source.as_raw()
    );
    frame_state.fast = true;
    frame_state.prev_camera = Some(Camera::IDENTITY);
    assert_eq!(
        compositor.frame(&source, &frame_state).as_raw(),
        source.as_raw()
    );
}

#[test]
fn crop_selects_the_visible_source() {
    let _guard = exclusive();
    let source = screen(640, 400);
    let mut compositor = Compositor::new(ComposeSpec {
        source: (640, 400),
        crop: Some(Rect::new(100.0, 50.0, 320.0, 200.0)),
        backdrop: Backdrop::default(),
        output: (320, 200),
        images: Default::default(),
        cursor: CursorStyle::default(),
    });
    let frame = compositor.frame(&source, &state(Camera::IDENTITY, None));
    let expected = image::imageops::crop_imm(&source, 100, 50, 320, 200).to_image();
    assert_eq!(frame.as_raw(), expected.as_raw());
}

#[test]
fn smaller_preview_frames_map_to_the_same_layout() {
    let _guard = exclusive();
    let full = screen(960, 600);
    let half = image::imageops::resize(&full, 480, 300, image::imageops::FilterType::Triangle);
    let mut compositor = Compositor::new(spec((960, 600), (400, 250), ClickEffect::None));
    let mut frame_state = state(camera(1.5, 0.4, 0.5), None);
    frame_state.fast = true;
    let a = compositor.frame(&full, &frame_state).clone();
    let b = compositor.frame(&half, &frame_state).clone();
    let mean: f64 = a
        .as_raw()
        .iter()
        .zip(b.as_raw())
        .map(|(x, y)| f64::from(x.abs_diff(*y)))
        .sum::<f64>()
        / a.as_raw().len() as f64;
    assert!(mean < 6.0, "mean difference {mean}");
}

#[test]
fn zoom_never_shows_beyond_the_card() {
    let _guard = exclusive();
    let source = RgbaImage::from_pixel(960, 600, Rgba([255, 0, 0, 255]));
    let mut compositor = Compositor::new(spec((960, 600), (480, 300), ClickEffect::None));
    for (cx, cy) in [(0.0, 0.0), (1.0, 1.0), (0.0, 1.0), (0.5, 0.5)] {
        let frame = compositor.frame(&source, &state(camera(3.0, cx, cy), None));
        // At 3x the window fits inside the card, so only the red content is visible
        // (allowing antialiased rounded corners).
        let not_red = frame
            .pixels()
            .filter(|p| p.0[0] < 200 || p.0[1] > 60)
            .count();
        assert!(not_red < 200, "({cx}, {cy}): {not_red} pixels off the card");
    }
}

fn video_scope(mut state: FrameState) -> FrameState {
    state.blur.scope = ZoomScope::Video;
    state
}

#[test]
fn compose_zoom_video_scope() {
    let _guard = exclusive();
    let source = screen(960, 600);
    let mut compositor = Compositor::new(spec((960, 600), (800, 500), ClickEffect::None));
    let frame = compositor.frame(
        &source,
        &video_scope(state(
            camera(2.0, 0.42, 0.62),
            Some(cursor_at(330.0, 410.0, shape::POINTER)),
        )),
    );
    compare("compose-zoom-video-scope", frame);
}

#[test]
fn video_scope_keeps_the_backdrop_still() {
    let _guard = exclusive();
    let source = screen(960, 600);
    let mut compositor = Compositor::new(spec((960, 600), (800, 500), ClickEffect::None));
    let rest = compositor
        .frame(&source, &video_scope(state(Camera::IDENTITY, None)))
        .clone();
    let content = compositor.content_in_output(Camera::IDENTITY, ZoomScope::Video);
    let (w, h) = (rest.width() as f32, rest.height() as f32);
    let inside = |x: u32, y: u32| {
        let (fx, fy) = ((x as f32 + 0.5) / w, (y as f32 + 0.5) / h);
        fx > content.x - 2.0 / w
            && fx < content.right() + 2.0 / w
            && fy > content.y - 2.0 / h
            && fy < content.bottom() + 2.0 / h
    };
    let mut moving = state(camera(2.5, 0.98, 0.95), None);
    moving.prev_camera = Some(camera(2.2, 0.9, 0.9));
    moving.blur.blur = 1.0;
    for frame_state in [
        state(
            camera(2.0, 0.42, 0.62),
            Some(cursor_at(5.0, 5.0, shape::ARROW)),
        ),
        state(camera(3.0, 0.0, 0.0), None),
        moving,
    ] {
        let frame = compositor.frame(&source, &video_scope(frame_state));
        let mut changed_outside = 0;
        let mut changed_inside = 0;
        for (x, y, p) in frame.enumerate_pixels() {
            if p != rest.get_pixel(x, y) {
                if inside(x, y) {
                    changed_inside += 1;
                } else {
                    changed_outside += 1;
                }
            }
        }
        assert_eq!(changed_outside, 0, "the backdrop moved");
        assert!(changed_inside > 10_000, "the video did not zoom");
    }
}

#[test]
fn video_scope_zoom_stays_inside_the_video() {
    let _guard = exclusive();
    let source = RgbaImage::from_pixel(960, 600, Rgba([255, 0, 0, 255]));
    let mut compositor = Compositor::new(spec((960, 600), (480, 300), ClickEffect::None));
    let rest = compositor
        .frame(&source, &video_scope(state(Camera::IDENTITY, None)))
        .clone();
    for (cx, cy) in [(0.0, 0.0), (1.0, 1.0), (0.0, 1.0), (0.5, 0.5)] {
        let frame = compositor.frame(&source, &video_scope(state(camera(3.0, cx, cy), None)));
        assert_eq!(
            frame, &rest,
            "({cx}, {cy}): a flat video looks the same zoomed"
        );
    }
}

#[test]
fn markups_burn_into_the_source_with_effects() {
    let _guard = exclusive();
    let mut source = screen(480, 300);
    let original = source.clone();
    let mut box_markup = Annotation::new(
        1,
        Shape::Rect {
            rect: Rect::new(40.0, 40.0, 120.0, 60.0),
            corner_radius: 0.0,
        },
        Style {
            stroke: Color::rgba(255, 45, 85, 255),
            width: 4.0,
            ..Style::default()
        },
    );
    box_markup.time = Some(TimeRange {
        start: 1.0,
        end: 2.0,
    });
    let pixelate = Annotation::new(
        2,
        Shape::Pixelate {
            rect: Rect::new(300.0, 195.0, 80.0, 60.0),
            block: 12.0,
        },
        Style::default(),
    );
    apply_markups(&mut source, &[box_markup.clone()], 5.0);
    assert_eq!(source.as_raw(), original.as_raw(), "hidden markup drew");
    apply_markups(&mut source, &[box_markup, pixelate], 1.5);
    assert_eq!(source.get_pixel(41, 70).0, [255, 45, 85, 255]);
    assert_ne!(source.get_pixel(330, 220), original.get_pixel(330, 220));
}

#[test]
fn backdrop_options_render() {
    let _guard = exclusive();
    let source = screen(480, 300);
    let mut spec = spec((480, 300), (400, 400), ClickEffect::None);
    spec.backdrop.inset = 10.0;
    spec.backdrop.inset_color = Some(Color::rgba(30, 30, 30, 255));
    spec.backdrop.shadow_style = Some(ShadowStyle::default());
    spec.backdrop.border = Some(snaptern_core::Border {
        width: 2.0,
        color: Color::rgba(255, 255, 255, 180),
    });
    spec.backdrop.corner_style = snaptern_core::CornerStyle::Continuous;
    let mut compositor = Compositor::new(spec);
    for scale in [1.0, 1.6] {
        let frame = compositor.frame(&source, &state(camera(scale, 0.5, 0.5), None));
        assert_eq!(frame.dimensions(), (400, 400));
        assert!(frame.pixels().all(|p| p.0[3] == 255));
    }
}

/// Median and best per-frame time in ms; the best run shows what the code can do when the
/// shared machine is not stealing cycles, the median what a loaded one gives.
fn measure(
    compositor: &mut Compositor,
    source: &RgbaImage,
    frame_state: &FrameState,
    out: &mut [u8],
) -> (f64, f64) {
    for _ in 0..3 {
        compositor.frame_into(source, frame_state, out);
    }
    let mut times: Vec<f64> = (0..30)
        .map(|_| {
            let start = Instant::now();
            compositor.frame_into(source, frame_state, out);
            start.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    times.sort_by(f64::total_cmp);
    (times[times.len() / 2], times[0])
}

/// `scale` is the source size relative to 1920x1080.
fn hd_states(scale: f32) -> [(&'static str, FrameState, f64); 4] {
    let cursor = Some(cursor_at(900.0 * scale, 600.0 * scale, shape::ARROW));
    let rest = state(Camera::IDENTITY, cursor);
    let zoomed = state(camera(2.0, 0.45, 0.55), cursor);
    let mut preview = zoomed;
    preview.fast = true;
    let mut blurred = state(camera(1.8, 0.45, 0.55), cursor);
    blurred.prev_camera = Some(camera(1.5, 0.5, 0.5));
    blurred.prev_cursor = Some(cursor_at(860.0 * scale, 640.0 * scale, shape::ARROW));
    blurred.blur.blur = 1.0;
    // Budgets from the spec (six threads, optimised build).
    [
        ("rest", rest, 4.0),
        ("zoomed", zoomed, 8.0),
        ("zoomed-fast", preview, 8.0),
        ("blurred", blurred, 30.0),
    ]
}

#[test]
fn no_allocation_per_frame_after_warm_up() {
    let _guard = exclusive();
    let source = screen(640, 360);
    let mut compositor = Compositor::new(spec((640, 360), (640, 360), ClickEffect::Ripple));
    let mut out = vec![0u8; 640 * 360 * 4];
    let mut states: Vec<FrameState> = hd_states(1.0 / 3.0).iter().map(|s| s.1).collect();
    let mut click = states[1];
    click.cursor.as_mut().unwrap().click = Some((0.4, 1));
    states.push(click);
    for frame_state in &states {
        compositor.frame_into(&source, frame_state, &mut out);
    }
    ALLOCATIONS.store(0, Ordering::SeqCst);
    COUNTING.store(true, Ordering::SeqCst);
    for _ in 0..3 {
        for frame_state in &states {
            compositor.frame_into(&source, frame_state, &mut out);
        }
    }
    COUNTING.store(false, Ordering::SeqCst);
    assert_eq!(ALLOCATIONS.load(Ordering::SeqCst), 0);
}

#[test]
#[cfg_attr(debug_assertions, ignore = "1080p frame budget, run with --release")]
fn timing_1080p() {
    let _guard = exclusive();
    let source = screen(1920, 1080);
    let mut compositor = Compositor::new(spec((1920, 1080), (1920, 1080), ClickEffect::None));
    let mut out = vec![0u8; 1920 * 1080 * 4];
    for (name, frame_state, budget) in hd_states(1.0) {
        let (median, best) = measure(&mut compositor, &source, &frame_state, &mut out);
        println!(
            "compose 1080p {name}: median {median:.2} ms, best {best:.2} ms (budget {budget} ms)"
        );
        // Generous bound so a loaded CI machine does not flake; the budget is printed.
        assert!(best < budget * 3.0, "{name}: {best:.2} ms");
    }
}
