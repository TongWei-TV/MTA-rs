//! BLE central：连接接收方 GATT，读取 DeviceInfo、写入 P2pInfo。
//!
//! 与 `gatt.rs`（接收方 GATT server）对称：
//! - `CHAR_STATUS` (00009954) 只读 → DeviceInfo JSON（含对端公钥 key）
//! - `CHAR_P2P`   (00009953) 只写 → P2pInfo JSON（ssid/psk/mac 加密）

use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use bluer::{gatt::remote::Characteristic, Adapter, Device};
use futures_util::StreamExt;
use serde_json::Value;
use tokio::time::timeout;
use tracing::{info, warn};

use mta_linux_core::{CHAR_P2P_UUID, CHAR_STATUS_UUID, SERVICE_UUID};
use crate::capture::{hex, json_fields, printable};

/// 单次 BLE 连接超时。手机 BLE 随机地址变化后，BlueZ 对旧地址的 Connect 会挂起
/// 约 2 分钟才报错（"the target object was either not present or removed"），
/// 必须自己限时，否则整个发送任务会被一个过期的设备地址拖死。
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// 单次特征读写超时。
const OP_TIMEOUT: Duration = Duration::from_secs(8);
/// 整个 BLE 握手（含重试）的总时限。
const READ_TOTAL_TIMEOUT: Duration = Duration::from_secs(45);

/// 连接设备并读 DeviceInfo（CHAR_STATUS）。
///
/// 带重试：BlueZ 设备对象可能在手机切换 WiFi/BLE 状态时被移除，
/// 重新 `adapter.device()` 拿新对象即可恢复；但整体有 45s 上限，
/// 避免手机换了 BLE 随机地址后一直重试过期对象。
pub async fn read_device_info(adapter: &Adapter, addr: bluer::Address) -> Result<(Device, Value)> {
    let deadline = tokio::time::Instant::now() + READ_TOTAL_TIMEOUT;
    let mut last: Option<anyhow::Error> = None;
    for attempt in 1..=8 {
        match read_device_info_once(adapter, addr).await {
            Ok(v) => return Ok(v),
            Err(e) => {
                last = Some(e);
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    break;
                }
                if attempt < 8 {
                    warn!("[BLE-C] 第 {attempt} 次读取失败，清理残留连接后重试…");
                    // le-connection-abort-by-local 常因残留连接：主动断开再重试。
                    if let Ok(dev) = adapter.device(addr) {
                        let _ = timeout(Duration::from_secs(3), dev.disconnect()).await;
                    }
                    let backoff = Duration::from_millis(1200 * attempt as u64);
                    let remain = deadline.saturating_duration_since(now);
                    tokio::time::sleep(backoff.min(remain)).await;
                }
            }
        }
    }
    Err(last
        .map(|e| e.context("连接手机蓝牙超时/失败（手机 BLE 地址可能已变化，请返回列表重新选择设备）"))
        .unwrap_or_else(|| anyhow!("读取 DeviceInfo 失败")))
}

async fn read_device_info_once(adapter: &Adapter, addr: bluer::Address) -> Result<(Device, Value)> {
    let dev = adapter.device(addr)?;

    // 必须先订阅设备事件再连接：bluer 的 services() 内部等 ServicesResolved
    // 信号，若没订阅就会漏掉该信号导致 "GATT services have not been resolved"。
    let mut events = dev.events().await.context("订阅 BLE 设备事件失败")?;

    if !dev.is_connected().await? {
        timeout(CONNECT_TIMEOUT, dev.connect())
            .await
            .map_err(|_| anyhow!("BLE 连接超时（{CONNECT_TIMEOUT:?}，手机可能已断开或地址已变化）"))?
            .context("BLE 连接失败")?;
    }
    info!("[BLE-C] 已连接 {}", addr);

    // 等服务解析完成（保留 events stream 存活，确保信号被消费）。
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        if dev.is_services_resolved().await.unwrap_or(false) {
            break;
        }
        if tokio::time::Instant::now() > deadline {
            return Err(anyhow!("等待 GATT 服务解析超时（请确认手机互传接收界面开着）"));
        }
        tokio::time::timeout(
            std::time::Duration::from_millis(500),
            events.next(),
        )
        .await
        .ok();
    }

    // 服务解析后读 CHAR_STATUS。
    let mut last = None;
    for _ in 0..8 {
        match find_characteristic(&dev, CHAR_STATUS_UUID).await {
            Ok(Some(ch)) => {
                let raw = timeout(OP_TIMEOUT, ch.read())
                    .await
                    .map_err(|_| anyhow!("读 CHAR_STATUS 超时"))?
                    .context("读 CHAR_STATUS 失败")?;
                let text = String::from_utf8_lossy(&raw);
                // ===== [CAP] 采集点：本机作为 central 从手机读到的 CHAR_STATUS =====
                info!("[CAP][SEND-BLE-READ][CHAR_STATUS] 手机返回 {} 字节 HEX={}", raw.len(), hex(&raw));
                info!("[CAP][SEND-BLE-READ][CHAR_STATUS] 文本 = {}", printable(&raw));
                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                    info!("[CAP][SEND-BLE-READ][CHAR_STATUS] 全部字段(含未知):\n{}", json_fields(&v));
                }
                let info: Value = serde_json::from_str(&text)
                    .with_context(|| format!("DeviceInfo JSON 解析失败: {text}"))?;
                info!("[BLE-C] CHAR_STATUS <- {text}");
                return Ok((dev, info));
            }
            Ok(None) => {}
            Err(e) => last = Some(e),
        }
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    }
    Err(last.unwrap_or_else(|| anyhow!("未找到 CHAR_STATUS ({CHAR_STATUS_UUID})")))
}

/// 向 CHAR_P2P 写入 P2pInfo JSON（可能带前导字节，接收方会跳过）。
pub async fn write_p2p_info(dev: &Device, info: &Value) -> Result<()> {
    let ch = find_characteristic(dev, CHAR_P2P_UUID)
        .await?
        .ok_or_else(|| anyhow!("未找到 CHAR_P2P ({CHAR_P2P_UUID})"))?;
    let text = serde_json::to_string(info).context("P2pInfo 序列化失败")?;
    // ===== [CAP] 采集点：本机写入手机的 P2pInfo（最终发送字节）=====
    info!("[CAP][SEND-BLE-WRITE][CHAR_P2P] 写入 {} 字节 HEX={}", text.len(), hex(text.as_bytes()));
    info!("[CAP][SEND-BLE-WRITE][CHAR_P2P] 文本 = {text}");
    if let Ok(v) = serde_json::from_str::<Value>(&text) {
        info!("[CAP][SEND-BLE-WRITE][CHAR_P2P] 全部字段(含未知):\n{}", json_fields(&v));
        if v.get("key").and_then(|k| k.as_str()).map(|s| !s.is_empty()).unwrap_or(false) {
            info!("[CAP][SEND-BLE-WRITE][CHAR_P2P] ⚠ key 非空 → ssid/psk/mac 为 AES-256-CTR 密文(base64)；port 明文");
        } else {
            info!("[CAP][SEND-BLE-WRITE][CHAR_P2P] key 为空 → 明文模式");
        }
    }
    timeout(OP_TIMEOUT, ch.write(text.as_bytes()))
        .await
        .map_err(|_| anyhow!("写 CHAR_P2P 超时（手机可能已断开蓝牙）"))?
        .context("写 CHAR_P2P 失败")?;
    info!("[BLE-C] CHAR_P2P 写入成功，等待对端按凭据连接");
    Ok(())
}

async fn find_characteristic(dev: &Device, uuid: bluer::Uuid) -> Result<Option<Characteristic>> {
    for service in dev.services().await? {
        if service.uuid().await? != SERVICE_UUID {
            continue;
        }
        for ch in service.characteristics().await? {
            if ch.uuid().await? == uuid {
                return Ok(Some(ch));
            }
        }
    }
    Ok(None)
}

/// 从 DeviceInfo 里取对端公钥（base64 DER）；缺失视为不加密。
pub fn peer_key(info: &Value) -> Option<&str> {
    info.get("key").and_then(|v| v.as_str()).filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::peer_key;
    use serde_json::json;

    #[test]
    fn peer_key_handles_missing_and_empty() {
        assert_eq!(peer_key(&json!({"mac": "x"})), None);
        assert_eq!(peer_key(&json!({"key": ""})), None);
        assert_eq!(peer_key(&json!({"key": "abc"})), Some("abc"));
    }
}
