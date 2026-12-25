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
