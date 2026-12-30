//! Pure logic of listening rooms (specs/019-listening-rooms): the invitation code, the messages
//! and their limits, the clock filter, the plan, a guest's correction rules and the request limit.
//!
//! No sockets, audio, wall clock or global state: every time is passed in as milliseconds on its
//! owner's monotonic clock, and random bytes are made by the caller. Times that go into messages
//! count from the moment the room was opened (host) or joined (guest): at most [`MAX_TIME_MS`].
//!
//! What arrives from other members is hostile, and with `panic = "abort"` any panic ends the app,
//! hence the lints below.
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::string_slice,
        clippy::unreachable,
        clippy::todo,
        clippy::unimplemented
    )
)]

pub mod clock;
pub mod deck;
pub mod follow;
pub mod guest;
pub mod host;
pub mod invite;
pub mod limits;
pub mod plan;
mod text;
pub mod wire;

pub use text::{MAX_NAME_CHARS, MAX_TEXT_CHARS};

/// The largest time or position a message may carry: 24 hours.
pub const MAX_TIME_MS: u64 = 24 * 60 * 60 * 1000;

/// A link with no message for longer than this is dead: without a relay iroh keeps a connection
/// «open» for minutes after the other side lost its network. Between admitted members something
/// goes each way every 10 s (the host's plan or a pong, the guest's ping).
pub const SILENCE_MS: u64 = 25_000;
/// The host's patience with a guest whose greeting says nothing of
/// [`beats`](wire::Message::Hello): one of 0.15.0 pings every 30 s only.
pub const OLD_SILENCE_MS: u64 = 75_000;
/// Longer than this between two ticks: the device slept or the process stalled, and what was sent
/// meanwhile may still wait to be read.
pub const WAKE_GAP_MS: u64 = 5_000;
/// After such a gap nobody is taken for silent for this long.
pub const WAKE_GRACE_MS: u64 = 3_000;
/// Two sides of the same track change are at most this far apart.
pub(crate) const BORDER_MS: u64 = 2_500;
