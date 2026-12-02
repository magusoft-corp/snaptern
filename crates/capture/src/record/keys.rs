//! Keyboard shortcuts pressed while recording, saved as `<stem>.keys.json` for the editor's
//! keystroke overlay. Only chords and special keys are kept
//! ([`chord_label`](snaptern_core::keys::chord_label)), never typing.
//! Available on X11 (XInput2 raw key events); elsewhere [`KeyRecorder::start`] returns `None`.

use snaptern_core::keys::{KeyStroke, KeyTrack, Modifiers, keys_path};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Recording time that stops while paused.
#[derive(Default)]
struct PauseClock {
    // Only the X11 listener reads the clock; the tests cover it everywhere.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    started: Option<Instant>,
    paused_at: Option<Instant>,
    paused_total: Duration,
}

impl PauseClock {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn now(&self) -> Option<f64> {
        if self.paused_at.is_some() {
            return None;
        }
        let started = self.started?;
        Some((started.elapsed() - self.paused_total).as_secs_f64())
    }
}

pub struct KeyRecorder {
    output: PathBuf,
    clock: Arc<Mutex<PauseClock>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<Vec<KeyStroke>>>,
}

impl KeyRecorder {
    /// Starts listening for shortcuts for the screen recording `screen_output`.
    pub fn start(screen_output: &Path) -> Option<KeyRecorder> {
        let clock = Arc::new(Mutex::new(PauseClock {
            started: Some(Instant::now()),
            ..PauseClock::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let handle = listen(Arc::clone(&clock), Arc::clone(&stop))?;
        Some(KeyRecorder {
            output: keys_path(screen_output),
            clock,
            stop,
            handle: Some(handle),
        })
    }

    pub fn pause(&self) {
        let mut c = self.clock.lock().unwrap_or_else(|e| e.into_inner());
        if c.paused_at.is_none() {
            c.paused_at = Some(Instant::now());
        }
    }

    pub fn resume(&self) {
        let mut c = self.clock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = c.paused_at.take() {
            c.paused_total += at.elapsed();
        }
    }

    /// Stops listening and writes the shortcuts (nothing is written when there were none).
    pub fn stop(mut self) -> std::io::Result<Option<PathBuf>> {
        self.stop.store(true, Ordering::Relaxed);
        let strokes = self
            .handle
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        if strokes.is_empty() {
            return Ok(None);
        }
        KeyTrack {
            version: 1,
            strokes,
        }
        .save(&self.output)?;
        Ok(Some(self.output.clone()))
    }
}

impl Drop for KeyRecorder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Whether shortcuts can be recorded in this session.
pub fn keystrokes_supported() -> bool {
    cfg!(target_os = "linux") && !crate::is_wayland() && std::env::var_os("DISPLAY").is_some()
}

#[cfg(target_os = "linux")]
fn listen(
    clock: Arc<Mutex<PauseClock>>,
    stop: Arc<AtomicBool>,
) -> Option<JoinHandle<Vec<KeyStroke>>> {
    if !keystrokes_supported() {
        return None;
    }
    let mut source = x11::KeySource::open()?;
    std::thread::Builder::new()
        .name("key-track".into())
        .spawn(move || {
            let mut out = Vec::new();
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(15));
                for keys in source.poll() {
                    let t = clock.lock().unwrap_or_else(|e| e.into_inner()).now();
                    if let Some(t) = t {
                        out.push(KeyStroke { t, keys });
                    }
                }
            }
            out
        })
        .ok()
}

#[cfg(not(target_os = "linux"))]
fn listen(_: Arc<Mutex<PauseClock>>, _: Arc<AtomicBool>) -> Option<JoinHandle<Vec<KeyStroke>>> {
    None
}

/// X keysym → key name used in labels; `None` for keys that are never shown on their own.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn keysym_name(sym: u32) -> Option<String> {
    let named = match sym {
        0xff0d | 0xff8d => "Enter",
        0xff1b => "Esc",
        0xff09 | 0xfe20 => "Tab",
        0xff08 => "Backspace",
        0xffff => "Delete",
        0x20 => "Space",
        0xff52 => "Up",
        0xff54 => "Down",
        0xff51 => "Left",
        0xff53 => "Right",
        0xff50 => "Home",
        0xff57 => "End",
        0xff55 => "PageUp",
        0xff56 => "PageDown",
        0xffbe..=0xffc9 => return Some(format!("F{}", sym - 0xffbe + 1)),
        0x61..=0x7a => return char::from_u32(sym - 0x20).map(String::from),
        0x21..=0x7e => return char::from_u32(sym).map(String::from),
        _ => return None,
    };
    Some(named.to_string())
}

/// The flag of `held` that keysym `sym` controls, when it is a modifier key.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn modifier_field(held: &mut Modifiers, sym: u32) -> Option<&mut bool> {
    match sym {
        0xffe1 | 0xffe2 => Some(&mut held.shift),
        0xffe3 | 0xffe4 => Some(&mut held.ctrl),
        0xffe7..=0xffea => Some(&mut held.alt),
        0xffeb | 0xffec => Some(&mut held.meta),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
mod x11 {
    use super::{Modifiers, keysym_name, modifier_field};
    use snaptern_core::keys::chord_label;
    use xcb::{x, xinput};

    pub(super) struct KeySource {
        conn: xcb::Connection,
        min_keycode: u32,
        per_code: usize,
        syms: Vec<u32>,
        root: x::Window,
        /// Modifiers held according to the raw events (cleared by the server's state).
        held: Modifiers,
        /// When a modifier press was last seen.
        pressed_at: std::time::Instant,
    }

    impl KeySource {
        pub fn open() -> Option<KeySource> {
            let (conn, screen) =
                xcb::Connection::connect_with_extensions(None, &[xcb::Extension::Input], &[])
                    .ok()?;
            let root = conn.get_setup().roots().nth(screen as usize)?.root();
            let setup = conn.get_setup();
            let (min, max) = (setup.min_keycode(), setup.max_keycode());
            let map = conn
                .wait_for_reply(conn.send_request(&x::GetKeyboardMapping {
                    first_keycode: min,
                    count: max - min + 1,
                }))
                .ok()?;
            let per_code = usize::from(map.keysyms_per_keycode()).max(1);
            let syms = map.keysyms().to_vec();
            let v = conn
                .wait_for_reply(conn.send_request(&xinput::XiQueryVersion {
                    major_version: 2,
                    // 2.2: raw events arrive even while another client grabs the keyboard.
                    minor_version: 2,
                }))
                .ok()?;
            if v.major_version() < 2 {
                return None;
            }
            let mask = xinput::EventMaskBuf::new(
                xinput::Device::AllMaster,
                &[xinput::XiEventMask::RAW_KEY_PRESS | xinput::XiEventMask::RAW_KEY_RELEASE],
            );
            conn.send_and_check_request(&xinput::XiSelectEvents {
                window: root,
                masks: &[mask],
            })
            .ok()?;
            Some(KeySource {
                conn,
                min_keycode: u32::from(min),
                per_code,
                syms,
                root,
                held: Modifiers::default(),
                pressed_at: std::time::Instant::now(),
            })
        }

        fn modifiers(&self) -> Option<Modifiers> {
            let c = &self.conn;
            let r = c
                .wait_for_reply(c.send_request(&x::QueryPointer { window: self.root }))
                .ok()?;
            let m = r.mask();
            Some(Modifiers {
                ctrl: m.contains(x::KeyButMask::CONTROL),
                alt: m.contains(x::KeyButMask::MOD1),
                shift: m.contains(x::KeyButMask::SHIFT),
                meta: m.contains(x::KeyButMask::MOD4),
            })
        }

        fn keysym(&self, code: u32) -> u32 {
            let i = code.saturating_sub(self.min_keycode) as usize * self.per_code;
            self.syms.get(i).copied().unwrap_or(0)
        }

        /// Labels of the shortcuts pressed since the last call.
        pub fn poll(&mut self) -> Vec<String> {
            let mut out = Vec::new();
            // Backstop for a release that never arrived (XI 2.2 delivers them during grabs,
            // older servers may not): a modifier the server says is up is cleared once its
            // press is older than any quick chord, so typing can't become "shortcuts".
            let settled = self.pressed_at.elapsed() > std::time::Duration::from_millis(300);
            match self.modifiers().filter(|_| settled) {
                _ if !settled => {}
                Some(now) => {
                    self.held.ctrl &= now.ctrl;
                    self.held.alt &= now.alt;
                    self.held.shift &= now.shift;
                    self.held.meta &= now.meta;
                }
                None => self.held = Modifiers::default(),
            }
            loop {
                match self.conn.poll_for_event() {
                    Ok(Some(xcb::Event::Input(xinput::Event::RawKeyPress(e)))) => {
                        let sym = self.keysym(e.detail());
                        if let Some(m) = modifier_field(&mut self.held, sym) {
                            *m = true;
                            self.pressed_at = std::time::Instant::now();
                        } else if let Some(name) = keysym_name(sym)
                            && let Some(label) = chord_label(self.held, &name)
                        {
                            out.push(label);
                        }
                    }
                    Ok(Some(xcb::Event::Input(xinput::Event::RawKeyRelease(e)))) => {
                        let sym = self.keysym(e.detail());
                        if let Some(m) = modifier_field(&mut self.held, sym) {
                            *m = false;
                        }
                    }
                    Ok(Some(_)) => {}
                    Ok(None) | Err(_) => break,
                }
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keysym_names() {
        assert_eq!(keysym_name(0x6b).as_deref(), Some("K"));
        assert_eq!(keysym_name(0x4b).as_deref(), Some("K"));
        assert_eq!(keysym_name(0xff0d).as_deref(), Some("Enter"));
        assert_eq!(keysym_name(0xffc0).as_deref(), Some("F3"));
        assert_eq!(keysym_name(0x2f).as_deref(), Some("/"));
        assert!(keysym_name(0xffe1).is_none());
        let mut m = Modifiers::default();
        assert!(modifier_field(&mut m, 0xffe3).is_some() && modifier_field(&mut m, 0x61).is_none());
    }

    #[test]
    fn clock_stops_while_paused() {
        let mut c = PauseClock {
            started: Some(Instant::now() - Duration::from_secs(5)),
            ..PauseClock::default()
        };
        assert!((c.now().unwrap() - 5.0).abs() < 0.1);
        c.paused_at = Some(Instant::now());
        assert_eq!(c.now(), None);
        c.paused_at = None;
        c.paused_total = Duration::from_secs(2);
        assert!((c.now().unwrap() - 3.0).abs() < 0.1);
    }
}
