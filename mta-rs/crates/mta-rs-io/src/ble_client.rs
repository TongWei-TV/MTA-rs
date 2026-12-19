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

use mta_rs_core::{CHAR_P2P_UUID, CHAR_STATUS_UUID, SERVICE_UUID};
use crate::capture::{hex, json_fields, printable};

/// 单次 BLE 连接超时。接收端 BLE 随机地址变化后，BlueZ 对旧地址的 Connect 会挂起
/// 约 2 分钟才报错（"the target object was either not present or removed"），
/// 必须自己限时，否则整个发送任务会被一个过期的设备地址拖死。
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// 单次特征读写超时。
const OP_TIMEOUT: Duration = Duration::from_secs(8);
/// 整个 BLE 握手（含重试）的总时限。
const READ_TOTAL_TIMEOUT: Duration = Duration::from_secs(45);
/// 连续多少次“本机中止 LE 连接”后，在错误里提示用户重置蓝牙。
const LOCAL_ABORT_RESET_THRESHOLD: u32 = 3;

fn is_local_abort(err: &anyhow::Error) -> bool {
    err.downcast_ref::<bluer::Error>()
        .map(|e| e.message.contains("le-connection-abort-by-local"))
        .unwrap_or(false)
}

/// 连接设备并读 DeviceInfo（CHAR_STATUS）。
///
/// 带重试：BlueZ 设备对象可能在接收端切换 WiFi/BLE 状态时被移除，
/// 重新 `adapter.device()` 拿新对象即可恢复；但整体有 45s 上限，
/// 避免接收端换了 BLE 随机地址后一直重试过期对象。
pub async fn read_device_info(adapter: &Adapter, addr: bluer::Address) -> Result<(Device, Value)> {
    let deadline = tokio::time::Instant::now() + READ_TOTAL_TIMEOUT;
    let mut last: Option<anyhow::Error> = None;
    let mut consecutive_local_aborts: u32 = 0;
    let mut max_local_aborts: u32 = 0;
    for attempt in 1..=8 {
        match read_device_info_once(adapter, addr, attempt).await {
            Ok(v) => return Ok(v),
            Err(e) => {
                if is_local_abort(&e) {
                    consecutive_local_aborts += 1;
                    max_local_aborts = max_local_aborts.max(consecutive_local_aborts);
                } else {
                    consecutive_local_aborts = 0;
                }
                last = Some(e);
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    break;
                }
                if attempt < 8 {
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
    match last {
        Some(e) if max_local_aborts >= LOCAL_ABORT_RESET_THRESHOLD => {
            Err(e.context(format!(
                "连续 {max_local_aborts} 次本机中止 BLE 连接 (le-connection-abort-by-local)，蓝牙可能卡住；请重置蓝牙（或关闭再打开蓝牙）后重试"
            )))
        }
        Some(e) => Err(e.context(
            "连接接收端蓝牙超时/失败（接收端 BLE 地址可能已变化，请返回列表重新选择设备）",
        )),
        None => Err(anyhow!("读取 DeviceInfo 失败")),
    }
}

async fn read_device_info_once(
    adapter: &Adapter,
    addr: bluer::Address,
    attempt: u8,
) -> Result<(Device, Value)> {
    let dev = adapter.device(addr).map_err(|e| {
        warn!("[BLE-C] 第 {attempt} 次获取接收端 BLE 设备对象失败: {e:#}");
        e
    })?;

    // 必须先订阅设备事件再连接：bluer 的 services() 内部等 ServicesResolved
    // 信号，若没订阅就会漏掉该信号导致 "GATT services have not been resolved"。
    let mut events = dev.events().await.map_err(|e| {
        warn!("[BLE-C] 第 {attempt} 次订阅接收端 BLE 设备事件失败: {e:#}");
        anyhow!(e).context("订阅 BLE 设备事件失败")
    })?;

    let connected = dev.is_connected().await.map_err(|e| {
        warn!("[BLE-C] 第 {attempt} 次查询接收端 BLE 连接状态失败: {e:#}");
        anyhow!(e).context("查询 BLE 连接状态失败")
    })?;
    if !connected {
        match timeout(CONNECT_TIMEOUT, dev.connect()).await {
            Err(_) => {
                let e = anyhow!("BLE 连接超时（{CONNECT_TIMEOUT:?}，接收端可能已断开或地址已变化）");
                warn!("[BLE-C] 第 {attempt} 次连接接收端蓝牙超时");
                return Err(e);
            }
            Ok(Err(e)) => {
                let e = anyhow::Error::new(e).context("BLE 连接失败");
                warn!("[BLE-C] 第 {attempt} 次连接接收端蓝牙失败: {e:#}");
                return Err(e);
            }
            Ok(Ok(())) => {}
        }
    }
    info!("[BLE-C] 已连接接收端 {}", addr);

    // 等服务解析完成（保留 events stream 存活，确保信号被消费）。
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        if dev.is_services_resolved().await.unwrap_or(false) {
            break;
        }
        if tokio::time::Instant::now() > deadline {
            let e = anyhow!("等待 GATT 服务解析超时（请确认接收端互传接收界面开着）");
            warn!("[BLE-C] 第 {attempt} 次等待 GATT 服务解析超时");
            return Err(e);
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
                info!("[BLE-C] 已向接收端发起 CHAR_STATUS 请求");
                let raw = match timeout(OP_TIMEOUT, ch.read()).await {
                    Err(_) => {
                        warn!("[BLE-C] 第 {attempt} 次请求 CHAR_STATUS 超时");
                        return Err(anyhow!("读 CHAR_STATUS 超时"));
                    }
                    Ok(Err(e)) => {
                        let e = anyhow::Error::new(e).context("读 CHAR_STATUS 失败");
                        warn!("[BLE-C] 第 {attempt} 次请求 CHAR_STATUS 失败: {e:#}");
                        return Err(e);
                    }
                    Ok(Ok(raw)) => raw,
                };
                let text = String::from_utf8_lossy(&raw);
                // ===== [CAP] 采集点：本机作为 central 从接收端读到的 CHAR_STATUS =====
                info!("[CAP][SEND-BLE-READ][CHAR_STATUS] 接收端返回 {} 字节 HEX={}", raw.len(), hex(&raw));
                info!("[CAP][SEND-BLE-READ][CHAR_STATUS] 文本 = {}", printable(&raw));
                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                    info!("[CAP][SEND-BLE-READ][CHAR_STATUS] 全部字段(含未知):\n{}", json_fields(&v));
                }
                let info: Value = match serde_json::from_str(&text) {
                    Ok(v) => v,
                    Err(e) => {
                        let e = anyhow::Error::new(e)
                            .context(format!("DeviceInfo JSON 解析失败: {text}"));
                        warn!("[BLE-C] 第 {attempt} 次解析 DeviceInfo JSON 失败: {e:#}");
                        return Err(e);
                    }
                };
                info!("[BLE-C] CHAR_STATUS <- {text}");
                return Ok((dev, info));
            }
            Ok(None) => {}
            Err(e) => last = Some(e),
        }
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    }
    if let Some(e) = last {
        warn!("[BLE-C] 第 {attempt} 次查找 CHAR_STATUS 特征失败: {e:#}");
        Err(e)
    } else {
        warn!("[BLE-C] 第 {attempt} 次未找到 CHAR_STATUS 特征 ({CHAR_STATUS_UUID})");
        Err(anyhow!("未找到 CHAR_STATUS ({CHAR_STATUS_UUID})"))
    }
}

/// 向 CHAR_P2P 写入 P2pInfo JSON（可能带前导字节，接收方会跳过）。
pub async fn write_p2p_info(dev: &Device, info: &Value) -> Result<()> {
    let ch = find_characteristic(dev, CHAR_P2P_UUID)
        .await?
        .ok_or_else(|| anyhow!("未找到 CHAR_P2P ({CHAR_P2P_UUID})"))?;
    let text = serde_json::to_string(info).context("P2pInfo 序列化失败")?;
    // ===== [CAP] 采集点：本机写入接收端的 P2pInfo（最终发送字节）=====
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
        .map_err(|_| anyhow!("写 CHAR_P2P 超时（接收端可能已断开蓝牙）"))?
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
