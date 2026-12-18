//! 配置模块已搬到 `mta-rs-core`（纯 std，无 glib 依赖）。
//! 这里 re-export 保持 GTK 前端的 `crate::config::*` 引用不变。

pub use mta_rs_core::config::*;
