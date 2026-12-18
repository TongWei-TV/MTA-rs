//! mta-linux-receiver：接收端装配层（BLE + GATT + 传输管线）。
//!
//! - [`service`]：可复用的接收服务（CLI / GTK 前端共用）
//! - `receive` bin：命令行常驻接收器

pub mod service;

pub use mta_linux_core::*;
pub use mta_linux_io::*;
pub use service::{Command, Config, Event};
