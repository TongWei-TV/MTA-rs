//! root P2P helper 的 D-Bus 客户端。
//!
//! helper 负责 unmanaged + 独立 wpa_supplicant + persistent 建组（见
//! `mta-rs-p2p-helper`）。本模块只做两件事：
//! - `available()` 判断 helper 是否在线；
//! - `create_group()` 用持久化的 SSID/PSK 与频段（2/5）调 helper 建组，返回 GroupInfo；
//! - `destroy_group()` 发送结束拆组。

use anyhow::{Context, Result};
use zbus::proxy;

#[proxy(
    interface = "io.github.mta_rs.P2PHelper",
    default_service = "io.github.mta_rs.P2PHelper",
    default_path = "/io/github/mta_rs/P2PHelper"
)]
trait Helper {
    #[zbus(name = "CreateGroup")]
    fn create_group(&self, ifname: &str, ssid: &str, psk: &str, band: u32, target_freq: u32)
        -> zbus::Result<(String, String, u32)>;
    #[zbus(name = "DestroyGroup")]
    fn destroy_group(&self) -> zbus::Result<()>;
    #[zbus(name = "Active")]
    fn active(&self) -> zbus::Result<bool>;
}

/// 检测 helper 是否可用：系统 D-Bus 上必须存在 `io.github.mta_rs.P2PHelper` 服务，
/// 且能响应 `Active()`。`HelperProxy::new()` 只构造占位代理，不会触发 D-Bus 激活，
/// 因此必须做一次真实方法调用才能发现 `.service` 缺失/被禁用。
///
/// 注意 `Active()` 的**返回值**表示「当前是否有活跃 P2P GO 会话」（supplicant_pid
/// 是否存在），空闲时正常返回 `false`；可用性只看这次调用是否成功。
pub async fn available() -> bool {
    let conn = match zbus::Connection::system().await {
        Ok(c) => c,
        Err(_) => return false,
    };
    let Ok(proxy) = HelperProxy::new(&conn).await else {
        return false;
    };
    proxy.active().await.is_ok()
}

/// 通过 helper 建组。ssid/psk 来自 p2p_group.json，构建后即是实际凭据，
/// 不需要从组对象读取。
pub async fn create_group(
    ifname: &str,
    id: &str,
    ssid: &str,
    psk: &str,
    band: u32,
    target_freq: u32,
) -> Result<super::p2p_go::GroupInfo> {
    let conn = zbus::Connection::system()
        .await
        .context("连接系统 D-Bus 失败")?;
    let proxy = HelperProxy::new(&conn)
        .await
        .context("找不到 P2P helper（请先安装并启动 mta-rs-p2p-helper.service）")?;
    let (bssid, p2p_dev_addr, actual_freq) = proxy
        .create_group(ifname, ssid, psk, band, target_freq)
        .await
        .with_context(|| {
            format!("helper CreateGroup 失败（band={band}, target_freq={target_freq}MHz）")
        })?;
    Ok(super::p2p_go::GroupInfo {
        id: id.to_string(),
        ssid: ssid.to_string(),
        psk: psk.to_string(),
        mac: bssid,
        p2p_dev_addr,
        ip: "192.168.49.1".into(),
        ifname: ifname.to_string(),
        freq: actual_freq,
    })
}

/// 通过 helper 拆组（发送结束调用）。
pub async fn destroy_group() -> Result<()> {
    let conn = zbus::Connection::system().await?;
    let proxy = HelperProxy::new(&conn).await?;
    proxy.destroy_group().await?;
    Ok(())
}
