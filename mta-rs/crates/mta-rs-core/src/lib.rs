//! mta-rs-core：MTA 协议核心（与 I/O 无关）
//!
//! - [`constants`]：UUID、版本、状态码
//! - [`brand`]：互传联盟品牌 ID 映射（APK 逆向实证）
//! - [`protocol`]：`type:id:name?json` 消息、ack/status、P2pInfo/DeviceInfo 模型

pub mod brand;
pub mod config;
pub mod constants;
pub mod protocol;
pub mod resources;
pub mod sender;
pub mod task_id;

pub use constants::*;
pub use protocol::*;
