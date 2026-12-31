//! The types Lim's server and clients share. No IO.
//!
//! Everything goes over the wire as serde JSON. The server is the only writer:
//! clients send [`Command`]s, the server appends [`Event`]s and broadcasts them,
//! and every replica is built from a [`Snapshot`] plus the events after it.

mod agent;
mod ask;
mod attachment;
mod command;
mod event;
mod frame;
mod id;
mod job;
mod node;
mod note;
mod review;
mod schedule;
mod snapshot;
mod terminal;
mod transcript;
mod widget;

pub use agent::*;
pub use ask::*;
pub use attachment::*;
pub use command::*;
pub use event::*;
pub use frame::*;
pub use id::*;
pub use job::*;
pub use node::*;
pub use note::*;
pub use review::*;
pub use schedule::*;
pub use snapshot::*;
pub use terminal::*;
pub use transcript::*;
pub use widget::*;

/// Sent in [`Hello`]; bumped when a frame changes incompatibly.
pub const PROTOCOL_VERSION: u32 = 2;
/// Stored with every event payload; bumped when an event changes incompatibly.
pub const EVENT_VERSION: u16 = 1;
/// Which packaged build this is; `scripts/bundle` sets it. The server records
/// it, so that a newer app can tell an older server is still running.
pub const BUILD: Option<&str> = option_env!("LIM_BUILD");
