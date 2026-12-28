//! Portable Kairo Node relay client core.
//!
//! This crate is intentionally independent from Android and NSH: it owns the
//! relay wire protocol, durable outbox, reconnect/ack state machine, and
//! observable phone state. Platform adapters only provide lifecycle, secure
//! config storage and UI.

pub mod client;
pub mod outbox;
pub mod protocol;

pub use client::{ConfigureResult, RelayClient, RelayStatus};
pub use outbox::{Outbox, OutboxStatus, PhoneObservation};
pub use protocol::{DeviceMeta, FieldValue, UplinkMessage};

pub const SYNC_CORE_VERSION: &str = env!("CARGO_PKG_VERSION");
