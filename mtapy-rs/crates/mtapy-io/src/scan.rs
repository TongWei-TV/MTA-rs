//! BLE central：扫描互传联盟设备（发送方的设备发现）。
//!
//! 与接收方的 [`crate::advertising`] 对称：接收方广播 `00003331` 主服务，
//! 发送方按这个 UUID 做发现过滤，再从 ServiceData 里解析设备名与 RSSI。
//!
//! 过滤策略（与实现说明书 §3.4.1 / §15 真机校准一致）：
//! - **主服务 UUID `00003331-...` 是硬门槛**：必须命中，否则不认为是 MTA 设备
//!   （§15.9 实测改掉后手机列表里看不到本机）。
//! - ServiceData 格式有两种，均要兼容：
//!   - 魅族：`00000132`（或 `00000100`） value = 10B ASCII hex 前缀 + 15B 名称 + 2B 标志；
//!   - 小米/catshare：`000001ff` / `0000ffff`，名称同样在 15B 定长字段里。
//! - 名称解析兜底顺序：Common Name/Device.name → 各 ServiceData 里的 15B 名称。
//!   RSSI 用 `Device::rssi()`，拿不到就按未知（0）处理。

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use anyhow::{Context, Result};
use bluer::{Adapter, AdapterEvent, DiscoveryFilter, DiscoveryTransport};
use futures_util::StreamExt;
use tracing::{info, warn};

use mtapy_core::brand::{brand_from_uuid_str, brand_name, flags_from_u16};
use mtapy_core::{effective_service_uuid, ADV_SERVICE_UUID};

/// 扫描到的设备（发送面板展示用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundDevice {
    /// BlueZ 设备地址（MAC）。
    pub address: String,
    /// 展示名：优先 ServiceData 里的 15B 名称，其次 BlueZ 名称。
    pub name: String,
    /// RSSI（dBm）；0 表示暂未取到。
    pub rssi: i16,
    /// 主广播 ServiceData 的品牌 ID（UUID 低字节）；None = 未解析到。
    pub brand: Option<u8>,
    /// 能力 flags（UUID 高字节）：bit0=5G、bit1=加密；None = 未解析到。
    pub flags: Option<u8>,
    /// 名字帧里的设备 ID 前缀（10 个 hex 字符）；用来合并同一台手机的多个 BLE 随机地址。
    pub id: Option<String>,
}

impl FoundDevice {
    pub fn new(address: String, name: String, rssi: i16) -> Self {
        Self {
            address,
            name,
            rssi,
            brand: None,
            flags: None,
            id: None,
        }
    }

    /// 品牌显示名（未知时显示"未知"）。
    pub fn brand_label(&self) -> &'static str {
        self.brand.map(brand_name).unwrap_or("未知")
    }
}

/// 从 ServiceData 里解析 15 字节定长名称字段。
///
/// 兼容三种布局（真机抓包 + 本项目广播）：
/// - 27 字节：10B 前缀 + 15B 名称 + 2B 标志（魅族 / derived / generic）；
/// - 25 字节：8B 零 + 2B 魔数 + 15B 名称（部分小米固件）；
/// - 任意长度 ≥ 15：从 offset 10 或 offset 0 试着取 15B 可打印 UTF-8。
pub fn name_from_service_data(data: &[u8]) -> Option<String> {
    // 优先按已知布局：10B 前缀 + 15B 名称
    if data.len() >= 25 {
        let name = decode_name(&data[10..25]);
        if name.is_some() {
            return name;
        }
    }
    // 小米 8B 零 + 2B 魔数 + 15B 名称
    if data.len() >= 25 && data[..8].iter().all(|b| *b == 0) {
        let name = decode_name(&data[10..25]);
        if name.is_some() {
            return name;
        }
    }
    None
}

/// 把 15 字节定长字段解成名称：截掉右侧 0x00，必须是可打印 UTF-8。
fn decode_name(field: &[u8]) -> Option<String> {
    let end = field.iter().position(|b| *b == 0).unwrap_or(field.len());
    let s = String::from_utf8_lossy(&field[..end]).trim().to_string();
    if s.is_empty() {
        return None;
    }
    // 名称必须是可打印字符，避免把魔数/二进制误当名称。
    if s.chars()
        .any(|c| c.is_control() || (!c.is_alphanumeric() && !" -_()[]·.私".contains(c)))
    {
        return None;
    }
    Some(s)
}

/// 判断设备的 ServiceUUIDs 是否命中 MTA 主服务。
///
/// 同时接受默认 UUID 与 `MTA_ADV_SERVICE_UUID` 覆盖值，便于实验配置下也能发现。
pub fn is_mta_uuids<'a, I>(uuids: I) -> bool
where
    I: IntoIterator<Item = &'a bluer::Uuid>,
{
    uuids.into_iter().any(|u| {
        *u == ADV_SERVICE_UUID || *u == effective_service_uuid()
    })
}

/// 收集一次设备属性，返回是否发现 MTA 设备。
async fn inspect_device(
    adapter: &Adapter,
    addr: bluer::Address,
    own_name: &str,
    logged_sd: &mut HashSet<String>,
) -> Option<FoundDevice> {
    let dev = adapter.device(addr).ok()?;

    let uuids = dev.uuids().await.ok().flatten().unwrap_or_default();
    if !is_mta_uuids(uuids.iter()) {
        return None;
    }

    let rssi = dev.rssi().await.ok().flatten().unwrap_or(0);

    // ServiceData 的 key 是 16-bit UUID（如 00000132-...），名称在 value 里。
    // 6B 帧 = 品牌帧（UUID 低字节=brand、高字节=能力位）；27B 帧 = 名字帧。
    let mut name = None;
    let mut brand = None;
    let mut flags = None;
    let mut dev_id: Option<String> = None;
    if let Some(sd) = dev.service_data().await.ok().flatten() {
        // 按 UUID 尾号排序，保证解析顺序稳定。
        let mut entries: Vec<_> = sd.into_iter().collect();
        entries.sort_by_key(|(k, _)| k.as_u128());
        for (key, data) in &entries {
            // [CAP] 逐字节记录手机广播的 ServiceData（每个 UUID+值只记一次，
            // 便于真机对照主广播 6B 与名字帧 27B 的构造规则）。
            let hex: String = data.iter().map(|b| format!("{b:02x}")).collect();
            let ascii: String = data
                .iter()
                .map(|b| if (0x20..0x7f).contains(b) { *b as char } else { '.' })
                .collect();
            let log_key = format!("{addr}|{key}|{hex}");
            if logged_sd.insert(log_key) {
                info!(
                    "[CAP][SCAN-SD] {} {} len={} hex={} ascii={ascii:?}",
                    addr,
                    key,
                    data.len(),
                    hex
                );
            }
            // 6 字节帧：从 UUID 解析品牌位与能力位。
            if data.len() == 6 {
                let u = key.to_string();
                if let Some(b) = brand_from_uuid_str(&u) {
                    brand = Some(b);
                    // flags 从 UUID 高字节取（16-bit 值右移 8 位）。
                    if let Some(first) = u.split('-').next() {
                        if first.len() == 8 {
                            if let Ok(v) = u16::from_str_radix(&first[4..8], 16) {
                                flags = Some(flags_from_u16(v));
                            }
                        }
                    }
                    tracing::debug!("[SCAN] 品牌帧 {} brand={} flags={:?}", u, b, flags);
                }
            }
            if name.is_none() {
                if let Some(n) = name_from_service_data(data) {
                    name = Some(n);
                }
            }
            // 名字帧布局：10B ASCII 设备 ID 前缀 + 15B 名称 + 2B 标志。
            if dev_id.is_none() && data.len() >= 25 {
                let prefix: String = data[..10]
                    .iter()
                    .map(|b| if (0x20..0x7f).contains(b) { *b as char } else { '\0' })
                    .collect();
                if prefix.chars().all(|c| c.is_ascii_hexdigit()) {
                    dev_id = Some(prefix.to_ascii_lowercase());
                }
            }
        }
    }

    let name = match name {
        Some(n) => n,
        None => dev
            .name()
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| addr.to_string()),
    };
    // 排除本机接收服务的广播（本机同时广播+扫描时会收到自己的 advertisement）。
    if name == own_name {
        return None;
    }
    let mut found = FoundDevice::new(addr.to_string(), name, rssi);
    found.brand = brand;
    found.flags = flags;
    found.id = dev_id;
    Some(found)
}

/// 扫描过程的消息：设备列表更新或致命错误。
#[derive(Debug, Clone)]
pub enum ScanMessage {
    Devices(Vec<FoundDevice>),
    Failed(String),
}

/// 在独立线程 + tokio runtime 里启动一轮 BLE 扫描，返回消息 channel。
///
/// **必须在 tokio runtime 上跑**：bluer/dbus-tokio 与 `tokio::time` 都依赖 tokio 上下文，
/// GTK 的 `glib::spawn_future_local` 没有 tokio reactor，直接 await `scan_devices`
/// 会静默失败（设备列表一直为空）。接收方服务也是同样的线程 + runtime 模式。
pub fn spawn_scan(duration: Duration) -> async_channel::Receiver<ScanMessage> {
    spawn_scan_named(duration, mtapy_core::system_device_name())
}

/// 同 [`spawn_scan`]，但用指定的本机名称过滤自己的广播。
pub fn spawn_scan_named(
    duration: Duration,
    own_name: String,
) -> async_channel::Receiver<ScanMessage> {
    let (tx, rx) = async_channel::unbounded();
    std::thread::Builder::new()
        .name("mtapy-scan".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = tx.try_send(ScanMessage::Failed(format!("创建 runtime 失败: {e}")));
                    return;
                }
            };
            let (dev_tx, dev_rx) = async_channel::unbounded::<Vec<FoundDevice>>();
            let forward = {
                let tx = tx.clone();
                std::thread::spawn(move || {
                    while let Ok(list) = dev_rx.recv_blocking() {
                        if tx.send_blocking(ScanMessage::Devices(list)).is_err() {
                            break;
                        }
                    }
                })
            };
            if let Err(e) = rt.block_on(scan_devices(duration, dev_tx, own_name)) {
                let _ = tx.try_send(ScanMessage::Failed(format!("{e:#}")));
            }
            // scan_devices 持有 dev_tx，返回后 drop → 转发线程退出。
            let _ = forward.join();
        })
        .expect("创建扫描线程失败");
    rx
}

/// 持续扫描 MTA 设备，把最新发现结果通过 `tx` 发出。
///
/// - 每轮扫描发现的设备做去重（同地址覆盖更新），定期把完整列表推送给 UI；
/// - 扫描 6 秒后自动停止发现会话，避免一直占用 BLE（UI 点"刷新"再开一轮）；
/// - `tx` 关闭时提前退出。
async fn scan_devices(
    duration: Duration,
    tx: async_channel::Sender<Vec<FoundDevice>>,
    own_name: String,
) -> Result<()> {
    let session = bluer::Session::new().await.context("连接 BlueZ 失败")?;
    let adapter = session
        .default_adapter()
        .await
        .context("找不到默认蓝牙适配器")?;

    if let Ok(false) = adapter.is_powered().await {
        adapter
            .set_powered(true)
            .await
            .context("打开蓝牙失败（GNOME 软阻塞时请先在快捷设置里打开）")?;
    }

    let filter = DiscoveryFilter {
        uuids: HashSet::from([effective_service_uuid()]),
        transport: DiscoveryTransport::Le,
        rssi: Some(-90),
        ..Default::default()
    };
    adapter
        .set_discovery_filter(filter)
        .await
        .context("设置 BLE 发现过滤失败")?;

    info!("[SCAN] 发现 MTA 设备（主服务 {}）…", effective_service_uuid());
    let events = adapter
        .discover_devices_with_changes()
        .await
        .context("启动 BLE 发现失败")?;
    futures_util::pin_mut!(events);

    let mut devices: HashMap<String, FoundDevice> = HashMap::new();
    let mut logged_sd: HashSet<String> = HashSet::new();
    let mut last_emit = std::time::Instant::now();
    let deadline = tokio::time::Instant::now() + duration;
    let mut tick = tokio::time::interval(Duration::from_secs(1));

    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {
                break;
            }
            Some(evt) = events.next() => {
                if let AdapterEvent::DeviceAdded(addr) = evt {
                    if let Some(d) = inspect_device(&adapter, addr, &own_name, &mut logged_sd).await {
                        // 同一台手机 BLE 随机地址会变，BlueZ 会保留新旧两个 Device。
                        // 名字帧里的设备 ID 相同 → 用 ID 作主键，只留最新地址，
                        // 否则列表出现两台同名设备、点旧地址必然连不上（真机踩过）。
                        let key = d.id.clone().unwrap_or_else(|| d.address.clone());
                        let changed = devices.get(&key) != Some(&d);
                        devices.insert(key, d);
                        if changed {
                            emit(&mut last_emit, &devices, &tx);
                        }
                    }
                }
            }
            _ = tick.tick() => {
                // RSSI 会随距离变化，定期把最新值推给 UI（限流 1s）。
                emit(&mut last_emit, &devices, &tx);
            }
            _ = tx.closed() => break,
        }
    }

    drop(events);
    emit(&mut last_emit, &devices, &tx);
    Ok(())
}

fn emit(
    last: &mut std::time::Instant,
    devices: &HashMap<String, FoundDevice>,
    tx: &async_channel::Sender<Vec<FoundDevice>>,
) {
    if last.elapsed() < Duration::from_millis(500) {
        return;
    }
    *last = std::time::Instant::now();
    let mut list: Vec<FoundDevice> = devices.values().cloned().collect();
    // 按信号强度排序（RSSI 越大越近）。
    list.sort_by(|a, b| b.rssi.cmp(&a.rssi).then_with(|| a.name.cmp(&b.name)));
    if tx.try_send(list).is_err() {
        warn!("[SCAN] UI 接收端已关闭");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_meizu_scan_service_data() {
        let mut data = Vec::new();
        data.extend_from_slice(b"2ec757c4ed"); // 10B 前缀
        let mut name = b"Xiaomi 13".to_vec();
        name.resize(15, 0);
        data.extend_from_slice(&name);
        data.extend_from_slice(&[0x00, 0x01]);
        assert_eq!(name_from_service_data(&data).as_deref(), Some("Xiaomi 13"));
    }

    #[test]
    fn parses_xiaomi_scan_service_data() {
        let mut data = vec![0u8; 8];
        data.extend_from_slice(&[0x2d, 0x3b]);
        let mut name = "OPPO Find X7".as_bytes().to_vec();
        name.resize(15, 0);
        data.extend_from_slice(&name);
        data.extend_from_slice(&[0x00, 0x01]);
        assert_eq!(name_from_service_data(&data).as_deref(), Some("OPPO Find X7"));
    }

    #[test]
    fn rejects_binary_junk_as_name() {
        let data = [0x01u8, 0x02, 0x03, 0xff, 0x00, 0x11];
        assert_eq!(name_from_service_data(&data), None);
    }
}
