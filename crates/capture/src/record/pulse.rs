//! Resolve the real microphone before opening FFmpeg's PulseAudio input.

use libpulse_binding as pulse;
use pulse::callbacks::ListResult;
use pulse::context::{Context, FlagSet, State};
use pulse::mainloop::standard::{IterateResult, Mainloop};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

struct Source {
    name: String,
    monitor: bool,
    muted: bool,
}

fn select_microphone<'a>(default: Option<&str>, sources: &'a [Source]) -> Option<&'a Source> {
    let mics = sources.iter().filter(|source| !source.monitor);
    mics.clone()
        .find(|source| Some(source.name.as_str()) == default)
        .or_else(|| mics.clone().find(|source| !source.muted))
        .or_else(|| mics.into_iter().next())
}

pub(super) fn microphone(warnings: &mut Vec<String>) -> Option<String> {
    let Some((default, sources)) = sources() else {
        warnings.push("microphone audio unavailable: could not query PulseAudio".into());
        return None;
    };
    let Some(source) = select_microphone(default.as_deref(), &sources) else {
        warnings.push("microphone audio unavailable: no microphone found".into());
        return None;
    };
    if source.muted {
        warnings.push("microphone audio is muted in system settings".into());
    }
    Some(source.name.clone())
}

fn sources() -> Option<(Option<String>, Vec<Source>)> {
    let mut mainloop = Mainloop::new()?;
    let mut context = Context::new(&mainloop, "Snaptern")?;
    context.connect(None, FlagSet::empty(), None).ok()?;
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut step = || {
        if Instant::now() >= deadline
            || !matches!(mainloop.iterate(false), IterateResult::Success(_))
        {
            return None;
        }
        std::thread::sleep(Duration::from_millis(2));
        Some(())
    };
    loop {
        match context.get_state() {
            State::Ready => break,
            state if state.is_good() => step()?,
            _ => return None,
        }
    }

    let default = Rc::new(RefCell::new(None));
    let sources = Rc::new(RefCell::new(Vec::new()));
    let introspector = context.introspect();
    let result = Rc::clone(&default);
    let server = introspector.get_server_info(move |info| {
        *result.borrow_mut() = info.default_source_name.as_ref().map(ToString::to_string);
    });
    let result = Rc::clone(&sources);
    let list = introspector.get_source_info_list(move |item| {
        if let ListResult::Item(info) = item
            && let Some(name) = &info.name
        {
            result.borrow_mut().push(Source {
                name: name.to_string(),
                monitor: info.monitor_of_sink.is_some(),
                muted: info.mute,
            });
        }
    });
    use pulse::operation::State::Running;
    while server.get_state() == Running || list.get_state() == Running {
        step()?;
    }
    Some((default.take(), sources.take()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_is_never_used_as_microphone() {
        let sources = [
            Source {
                name: "speaker.monitor".into(),
                monitor: true,
                muted: false,
            },
            Source {
                name: "built-in".into(),
                monitor: false,
                muted: true,
            },
            Source {
                name: "headset".into(),
                monitor: false,
                muted: false,
            },
        ];
        let selected = |default, sources| {
            select_microphone(Some(default), sources).map(|source| source.name.as_str())
        };
        assert_eq!(selected("speaker.monitor", &sources), Some("headset"));
        assert_eq!(selected("built-in", &sources), Some("built-in"));
        assert_eq!(selected("speaker.monitor", &sources[..2]), Some("built-in"));
        assert_eq!(selected("speaker.monitor", &sources[..1]), None);
    }

    #[test]
    fn a_disconnected_default_is_replaced_by_an_available_microphone() {
        let headset = Source {
            name: "headset".into(),
            monitor: false,
            muted: false,
        };
        let desktop = Source {
            name: "desktop-mic".into(),
            monitor: false,
            muted: false,
        };
        let sources = [headset, desktop];
        let default = Some("headset");
        assert_eq!(
            select_microphone(default, &sources).unwrap().name,
            "headset"
        );
        assert_eq!(
            select_microphone(default, &sources[1..]).unwrap().name,
            "desktop-mic"
        );
        assert!(select_microphone(default, &[]).is_none());
    }
}
