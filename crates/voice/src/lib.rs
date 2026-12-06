//! The narration of a recording in another voice, with the user's own ElevenLabs account.
//!
//! This is the only crate that talks to a voice service, and only when the user asks: listing
//! the account's voices, converting a sample, converting the speech. Everything else in
//! Snaptern stays offline; once converted, the new voice is on disk and exports need no
//! network.
//!
//! CONTRACT (the app and `snaptern-tools` code against these):
//!
//! * [`key`] — the API key in the system credential store ([`key::load`], [`key::save`],
//!   [`key::remove`]), `SNAPTERN_ELEVENLABS_API_KEY` / `ELEVENLABS_API_KEY` for scripts, a
//!   session-only copy where no store answers. [`key::ApiKey`] never prints.
//! * [`elevenlabs::Client`] — [`elevenlabs::Client::voices`],
//!   [`elevenlabs::Client::subscription`], [`elevenlabs::Client::convert`] (voice changer).
//! * [`replace`] — [`replace::plan`] (what would be uploaded and cost), [`replace::sample`],
//!   [`replace::replace`] (convert and assemble into a
//!   `snaptern_core::voice::VoiceReplacement`), [`replace::assemble_track`].

pub mod elevenlabs;
pub mod key;
pub mod replace;

pub use elevenlabs::{ApiError, Client, DEFAULT_MODEL, OutputFormat, Subscription, Voice};
pub use key::{ApiKey, KeySource};
pub use replace::{Plan, Progress, Request, Tracks, VoiceError};
