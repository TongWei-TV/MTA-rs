//! mta-rs-sender：发送端装配层（BLE central + P2P GO + WSS/HTTPS 传输）。
//!
//! - [`service`]：可复用的发送服务（GUI / CLI 共用）

pub mod service;

pub use mta_rs_core::*;
pub use mta_rs_io::*;
pub use service::{Event, SendControl, SendJob};
