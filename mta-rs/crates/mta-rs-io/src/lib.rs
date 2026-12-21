//! mta-rs-io：MTA 接收方的 I/O 层
//!
//! - [`advertising`]：LE 广播（主广播 + 扫描响应）
//! - [`capability`]：本机网卡/驱动能力探测与记录（主广播能力位）
//! - [`gatt`]：GATT server（CHAR_STATUS / CHAR_P2P）
//! - [`wifi`]：连手机 P2P 热点（nmcli）、探测 GO 地址
//! - [`wss`]：TLS + WebSocket 会话、下载 ZIP、解压

pub mod advertising;
pub mod bluez;
pub mod p2p_group;
pub mod capability;
pub mod ble_client;
pub mod bluez_monitor;
pub mod capture;
pub mod crypto;
pub mod device_id;
pub mod events;
pub mod gatt;
pub mod p2p_go;
pub mod p2p_helper;
pub mod scan;
pub mod sender_transport;
pub mod wifi;
pub mod wsframe;
pub mod wss;

pub use advertising::{
    cleanup_stale, ensure_connectable, make_main_service_data, make_scan_service_data,
    register_advertisement,
};
// AdvProfile 定义在 mta-rs-core，通过下面的 `pub use mta_rs_core::*` 已导出。
pub use events::{AskFn, FileMeta, SessionCtl, SessionEvent};
pub use gatt::{register_gatt, GattGuard};
pub use mta_rs_core::*;
