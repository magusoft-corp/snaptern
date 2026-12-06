//! Settings › Voice: the user's ElevenLabs API key. The credential store and the service are
//! slow (a keyring prompt, a network round trip), so every call runs on its own thread and
//! posts the result back to the window.

use crate::SettingsWindow;
use slint::ComponentHandle;
use snaptern_voice::{ApiError, Client, KeySource, Subscription, key};

/// `voice-key-state` in settings.slint (0, the default, is "checking").
const NONE: i32 = 1;
const STORE: i32 = 2;
const SESSION: i32 = 3;
const ENVIRONMENT: i32 = 4;

fn state_of(source: KeySource) -> i32 {
    match source {
        KeySource::Store => STORE,
        KeySource::Session => SESSION,
        KeySource::Environment => ENVIRONMENT,
    }
}

/// What the window shows: the key's state, its masked form, the account line and whether
/// that line is a problem.
struct View {
    state: i32,
    masked: String,
    account: Option<(String, bool)>,
}

fn post(weak: slint::Weak<SettingsWindow>, view: View) {
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(w) = weak.upgrade() {
            apply(&w, view);
        }
    });
}

fn apply(w: &SettingsWindow, view: View) {
    w.set_voice_key_state(view.state);
    w.set_voice_key_masked(view.masked.into());
    if let Some((text, error)) = view.account {
        w.set_voice_account(text.into());
        w.set_voice_account_error(error);
    }
    w.set_voice_busy(false);
}

fn current() -> View {
    match key::load() {
        Some((k, source)) => View {
            state: state_of(source),
            masked: k.masked(),
            account: None,
        },
        None => View {
            state: NONE,
            masked: String::new(),
            account: Some((String::new(), false)),
        },
    }
}

/// `81200` → `81,200`.
pub(crate) fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `creator` → `Creator plan · 81,200 credits left`.
pub fn account_line(sub: &Subscription) -> String {
    let tier = sub.tier.replace('_', " ");
    let mut chars = tier.chars();
    let name = chars
        .next()
        .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_else(|| "Unknown".into());
    let mut line = format!("{name} plan · {} credits left", thousands(sub.remaining()));
    if sub.tier.eq_ignore_ascii_case("free") {
        line.push_str(" · no commercial use");
    }
    line
}

/// Asks ElevenLabs about the account: the plan and credits, or only whether the key works
/// when it may not read them.
fn test(client: &Client) -> (String, bool) {
    match client.subscription() {
        Ok(sub) => (account_line(&sub), false),
        Err(ApiError::Forbidden(_)) => match client.voices() {
            Ok(_) => (
                "Connected. The key can't read your plan and credits (allow User for it).".into(),
                false,
            ),
            Err(e) => (capitalised(&e.to_string()), true),
        },
        Err(e) => (capitalised(&e.to_string()), true),
    }
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_default()
}

/// Reads where the key is (without asking the service) when Settings opens.
pub fn refresh_settings(w: &SettingsWindow) {
    w.set_voice_store(key::store_name().into());
    w.set_voice_busy(true);
    let weak = w.as_weak();
    std::thread::spawn(move || {
        post(weak, current());
    });
}

pub fn connect_settings(w: &SettingsWindow) {
    w.on_voice_save_key({
        let weak = w.as_weak();
        move |text| {
            let Some(w) = weak.upgrade() else { return };
            w.set_voice_busy(true);
            let weak = weak.clone();
            let text = zeroize::Zeroizing::new(text.to_string());
            std::thread::spawn(move || {
                let view = match key::save(&text) {
                    Ok((source, store_error)) => {
                        let (k, _) = key::load().unzip();
                        let masked = k.map(|k| k.masked()).unwrap_or_default();
                        // Check the new key right away: a typo shows up here, not in the editor.
                        let account = match key::ApiKey::parse(&text) {
                            Some(k) => {
                                let (line, error) = test(&Client::new(k));
                                match store_error {
                                    Some(e) if !error => {
                                        (format!("{line}. {}", capitalised(&e.to_string())), false)
                                    }
                                    _ => (line, error),
                                }
                            }
                            None => (String::new(), false),
                        };
                        View {
                            state: state_of(source),
                            masked,
                            account: Some(account),
                        }
                    }
                    Err(e) => View {
                        state: NONE,
                        masked: String::new(),
                        account: Some((capitalised(&e.to_string()), true)),
                    },
                };
                post(weak, view);
            });
        }
    });

    w.on_voice_test_key({
        let weak = w.as_weak();
        move || {
            let Some(w) = weak.upgrade() else { return };
            w.set_voice_busy(true);
            w.set_voice_account("Asking ElevenLabs…".into());
            w.set_voice_account_error(false);
            let weak = weak.clone();
            std::thread::spawn(move || {
                let mut view = current();
                if let Some((k, _)) = key::load() {
                    view.account = Some(test(&Client::new(k)));
                }
                post(weak, view);
            });
        }
    });

    w.on_voice_remove_key({
        let weak = w.as_weak();
        move || {
            let Some(w) = weak.upgrade() else { return };
            w.set_voice_busy(true);
            let weak = weak.clone();
            std::thread::spawn(move || {
                let removed = key::remove();
                let mut view = current();
                if let Err(e) = removed {
                    view.account = Some((capitalised(&e.to_string()), true));
                }
                post(weak, view);
            });
        }
    });
}

/// A saved key on a Creator plan, for `--screenshots`.
pub fn demo_settings(w: &SettingsWindow) {
    w.set_voice_store(key::store_name().into());
    apply(
        w,
        View {
            state: STORE,
            masked: "sk_…3f9a".into(),
            account: Some(("Creator plan · 81,200 credits left".into(), false)),
        },
    );
}

/// The page before a key is added, for `--screenshots`.
pub fn demo_no_key(w: &SettingsWindow) {
    apply(
        w,
        View {
            state: NONE,
            masked: String::new(),
            account: Some((String::new(), false)),
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_lines_read_naturally() {
        let sub = |tier: &str, used, limit| Subscription {
            tier: tier.into(),
            used,
            limit,
        };
        assert_eq!(
            account_line(&sub("creator", 18_800, 100_000)),
            "Creator plan · 81,200 credits left"
        );
        assert_eq!(
            account_line(&sub("free", 0, 10_000)),
            "Free plan · 10,000 credits left · no commercial use"
        );
        assert_eq!(
            account_line(&sub("growing_business", 0, 1_000_000)),
            "Growing business plan · 1,000,000 credits left"
        );
        assert_eq!(thousands(999), "999");
    }
}
