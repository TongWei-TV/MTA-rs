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

use mta_rs_core::brand::{brand_from_uuid_str, brand_name, flags_from_u16};
use mta_rs_core::{effective_service_uuid, ADV_SERVICE_UUID};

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
}

impl FoundDevice {
    pub fn new(address: String, name: String, rssi: i16) -> Self {
        Self {
            address,
            name,
            rssi,
            brand: None,
            flags: None,
        }
    }

    /// 品牌显示名（未知时显示"未知"）。
    pub fn brand_label(&self) -> String {
        self.brand.map(brand_name).unwrap_or_else(|| "未知".to_string())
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
    // 名称必须是可打印文本：只拒绝控制字符（含 emoji/中文/标点等所有可打印 Unicode）。
    // 旧版白名单只含一个中文"私"，导致"童炜的Redmi"这类正常中文名被误判为不可打印。
    if s.chars().any(|c| c.is_control()) {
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

/// 每台在场设备打一行统一信息（addr/name/rssi/uuids/是否 MTA）。
/// 不去重：每次 DeviceAdded 事件（含属性晚到重发）都打一行，扫到就显示。
fn log_device<'a, I>(addr: &bluer::Address, name: &str, rssi: i16, uuids: I, mta: bool, quiet: bool)
where
    I: IntoIterator<Item = &'a bluer::Uuid>,
{
    // 静音（选完设备开始发送后）：扫描继续跑，但不再刷 SCAN-DEV 日志。
    if quiet {
        return;
    }
    let uuid_str: Vec<String> = uuids.into_iter().map(|u| u.to_string()).collect();
    // MTA 设备是发现链路的核心信号，用 info；非 MTA 的普通 BLE 设备只作背景观测，
    // 降到 debug，避免默认 info 级别下刷屏淹没判别信息。
    if mta {
        info!(
            "[CAP][SCAN-DEV] addr={} name={:?} rssi={} uuids=[{}] mta=true",
            addr,
            name,
            rssi,
            uuid_str.join(",")
        );
    } else {
        tracing::debug!(
            "[CAP][SCAN-DEV] addr={} name={:?} rssi={} uuids=[{}] mta=false",
            addr,
            name,
            rssi,
            uuid_str.join(",")
        );
    }
}

/// 收集一次设备属性，返回是否发现 MTA 设备。
async fn inspect_device(
    adapter: &Adapter,
    addr: bluer::Address,
    own_name: &str,
    logged_sd: &mut HashSet<String>,
    quiet: &std::sync::atomic::AtomicBool,
) -> Option<FoundDevice> {
    use std::sync::atomic::Ordering;
    let dev = adapter.device(addr).ok()?;

    // 跳过 BlueZ 缓存回放设备：discover_devices() 启动时会把"已知设备表"里的
    // 全部地址包装成 DeviceAdded 发出来，其中可能有早已不在场的设备；这类设备的
    // RSSI 属性为 None（bluer 文档：`None` if the device is known, but not
    // currently present），既连不上、也不受 RSSI filter 约束，对发现逻辑无用，
    // 还会污染 [CAP][SCAN-RAW] 判别信号。属性晚到的情况由 with_changes 在属性
    // 变化时重发 DeviceAdded 补上，不会漏掉真正在场的设备。
    let rssi = match dev.rssi().await.ok().flatten() {
        Some(r) => r,
        None => return None,
    };

    let uuids = dev.uuids().await.ok().flatten().unwrap_or_default();
    // 空 UUID 设备（广播包不带 Service UUID AD structure，如多数耳机/信标/
    // 传感器）必然不是 MTA（没有 3331），记进 [CAP][SCAN-RAW] 只会淹没判别
    // 信号，直接跳过。属性晚到的设备由 with_changes 在 UUID 填上后重发
    // DeviceAdded 补判，不会漏掉真 MTA。
    if uuids.is_empty() {
        return None;
    }
    if !is_mta_uuids(uuids.iter()) {
        // 统一记一台在场设备的信息（非 MTA）。能看到普通设备 = 射频在扫 +
        // BlueZ 会话在跑 + D-Bus 事件在送达，可否定 discovery 全局卡死。
        let name = dev.name().await.ok().flatten().unwrap_or_default();
        log_device(&addr, &name, rssi, uuids.iter(), false, quiet.load(Ordering::Relaxed));
        return None;
    }

    // ServiceData 的 key 是 16-bit UUID（如 00000132-...），名称在 value 里。
    // 6B 帧 = 品牌帧（UUID 低字节=brand、高字节=能力位）；27B 帧 = 名字帧。
    let mut name = None;
    let mut brand = None;
    let mut flags = None;
    // 名字帧（扫描响应，27B ServiceData）是否到齐。判定阈值对齐 APK
    // MutualSendingActivity.n0()：长度 > 26 视为名字帧、取 data[10..25] 当设备名。
    // 6B 品牌帧先到、名字帧晚到是真机常态；名字帧里才有设备名（也是去重主键）。
    // 没拿到之前先不列入，避免列表先闪现"00000332-..." 占位行再消失。
    let mut has_name_frame = false;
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
            if logged_sd.insert(log_key) && !quiet.load(Ordering::Relaxed) {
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
            // 名字帧判定对齐 APK MutualSendingActivity.n0()：长度 > 26
            // （即 27B）才视为名字帧，取 data[10..25] 当设备名。各厂商布局
            // 不同：魅族 10B hex 前缀 + 15B 名称，小米/catshare 8B 零 +
            // 2B 厂商标识 + 15B 名称，但 APK 都只读 [10..25]，不碰前缀。
            if data.len() > 26 {
                has_name_frame = true;
            }
            if name.is_none() {
                if let Some(n) = name_from_service_data(data) {
                    name = Some(n);
                }
            }
            // 前导字节（主广播 6B value / 名字帧 [0:10]）跨厂商布局不统一，
            // 且 2B 厂商魔数不是设备唯一 ID —— 不用于身份判断，只作抓包取证
            // （见 docs/通信方法与数据构造规则.md §1.3 注④）。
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
    // 等名字帧到齐再列入：6B 品牌帧先到、27B/25B 名字帧晚到是真机常态。
    // 名字帧里才有设备名，提前列入会出现"00000332-..." 的占位行、随后再消失；
    // 这里先跳过，BlueZ 在属性变化（名字帧到达）时会重发 DeviceAdded 事件，
    // 下一轮 inspect_device 再把它列入。
    if !has_name_frame {
        return None;
    }
    // MTA 设备也走统一日志，此时 name 已由名字帧解析出。
    log_device(&addr, &name, rssi, uuids.iter(), true, quiet.load(Ordering::Relaxed));
    let mut found = FoundDevice::new(addr.to_string(), name, rssi);
    found.brand = brand;
    found.flags = flags;
    Some(found)
}

/// 常驻扫描控制器：持有设备列表接收端与停止信号。
///
/// 与 `spawn_scan`（跑完固定时长自动停）不同，常驻扫描会一直跑，
/// 直到调用 `stop()`——用于"发送与扫描并行"：选机阶段定期读列表，
/// 发送阶段停止读取但扫描继续，发送结束后再 stop。
pub struct ScanController {
    rx: async_channel::Receiver<Vec<FoundDevice>>,
    /// 扫描运行期致命错误（如蓝牙关闭导致 discovery 流中止）。
    err_rx: async_channel::Receiver<String>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    reset: std::sync::Arc<std::sync::atomic::AtomicBool>,
    quiet: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl ScanController {
    /// 同步取最新设备列表（阻塞等待下一批更新）。
    pub fn next_list(&self) -> Option<Vec<FoundDevice>> {
        self.rx.recv_blocking().ok()
    }

    /// 在同步上下文里带超时取列表（供 CLI 选机循环每 2 秒刷新用）。
    pub fn try_next_list(&self, timeout: std::time::Duration) -> Option<Vec<FoundDevice>> {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().ok()?;
        rt.block_on(async {
            match tokio::time::timeout(timeout, self.rx.recv()).await {
                Ok(Ok(v)) => Some(v),
                _ => None,
            }
        })
    }

    /// 取当前最新列表：清空队列里积压的旧推送，返回最后一条；无新推送返回 None。
    /// 配合"每 2 秒读取、有变化才更新"的 UI 刷新：避免读到队列里的过期副本。
    pub fn latest_list(&self) -> Option<Vec<FoundDevice>> {
        let mut latest = None;
        while let Ok(v) = self.rx.try_recv() {
            latest = Some(v);
        }
        latest
    }

    /// 取扫描运行期致命错误（只取一次）；None = 扫描正常。
    pub fn try_take_error(&self) -> Option<String> {
        self.err_rx.try_recv().ok()
    }

    /// 请求停止扫描（扫描线程在下一轮循环退出，BlueZ discovery 随之停止）。
    pub fn stop(&self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// 请求清空所有已发现设备，重新按发现顺序计数（不重启 BlueZ discovery）。
    /// 扫描线程下一轮清空内部列表并推送空列表，CLI 收到后刷新为空。
    pub fn reset(&self) {
        self.reset.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// 静音/恢复扫描日志：选完设备开始发送后调用，扫描线程继续运行但不再打印
    /// `[CAP][SCAN-DEV]` / `[CAP][SCAN-SD]`，避免刷屏淹没发送状态输出。
    pub fn set_quiet(&self, on: bool) {
        self.quiet.store(on, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Drop for ScanController {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 启动常驻扫描：返回控制器，扫描在独立线程 + tokio runtime 上持续运行。
pub fn spawn_scan_continuous(own_name: String) -> ScanController {
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let (tx, rx) = async_channel::bounded::<Vec<FoundDevice>>(4);
    let (err_tx, err_rx) = async_channel::bounded::<String>(1);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();
    let reset = Arc::new(AtomicBool::new(false));
    let reset_thread = reset.clone();
    let quiet = Arc::new(AtomicBool::new(false));
    let quiet_thread = quiet.clone();

    std::thread::Builder::new()
        .name("mta-rs-scan-continuous".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = err_tx.try_send(format!("创建 runtime 失败: {e}"));
                    return;
                }
            };
            if let Err(e) = rt.block_on(scan_devices_continuous(tx.clone(), err_tx.clone(), own_name, stop_thread, reset_thread, quiet_thread)) {
                let _ = err_tx.try_send(format!("{e:#}"));
            }
        })
        .expect("创建常驻扫描线程失败");

    // 致命错误在 next_list 前先打日志（若调用方还没开始读）。
    if let Ok(msg) = err_rx.try_recv() {
        warn!("[SCAN] 常驻扫描启动失败: {msg}");
    }
    ScanController { rx, err_rx, stop, reset, quiet }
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
    // 过滤本机广播用 system_device_name()：名字帧 [10:25] 为空时回退系统主机名，
    // receiver service 与 CLI 都是这么构造广播名的（§1.3 注③）。
    spawn_scan_named(duration, mta_rs_core::system_device_name())
}

/// 同 [`spawn_scan`]，但用指定的本机名称过滤自己的广播。
pub fn spawn_scan_named(
    duration: Duration,
    own_name: String,
) -> async_channel::Receiver<ScanMessage> {
    let (tx, rx) = async_channel::unbounded();
    std::thread::Builder::new()
        .name("mta-rs-scan".into())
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

    // 不设 BlueZ 层 UUID 过滤：只按 transport/rssi 收全部 BLE 设备，
    // MTA 设备判定完全交给应用层 is_mta_uuids()。这样既能观测"扫描链路是否
    // 活着"（有普通设备 = 射频在扫 + BlueZ 会话在跑 + D-Bus 事件在送达 →
    // 否定 discovery 卡死），又能区分"UUID filter 状态坏掉"这一假说。
    // 观察到被过滤掉的普通设备用 [CAP][SCAN-RAW] 记录（见 inspect_device）。
    let filter = DiscoveryFilter {
        transport: DiscoveryTransport::Le,
        rssi: Some(-90),
        // 关闭 BlueZ 的重复数据过滤：小米 MTA 广播空闲降频到 1000ms，且名字帧
        // 在 SCAN_RSP 里、3331 偶发出现。开启后每包广告/ScanRsp 都发属性更新，
        // 提高在短扫描窗口内捕获 3331 主服务与名字帧的概率；代价是事件量增大。
        duplicate_data: true,
        ..Default::default()
    };
    adapter
        .set_discovery_filter(filter)
        .await
        .context("设置 BLE 发现过滤失败")?;

    info!(
        "[SCAN] 开始 BLE 发现（不过滤 UUID，应用层判定主服务 {}）…",
        effective_service_uuid()
    );
    let events = adapter
        .discover_devices_with_changes()
        .await
        .context("启动 BLE 发现失败")?;
    futures_util::pin_mut!(events);

    let mut devices: HashMap<String, FoundDevice> = HashMap::new();
    let mut logged_sd: HashSet<String> = HashSet::new();
    let mut last_emit = std::time::Instant::now();
    let quiet = std::sync::atomic::AtomicBool::new(false);
    let deadline = tokio::time::Instant::now() + duration;
    let mut tick = tokio::time::interval(Duration::from_secs(1));

    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {
                break;
            }
            Some(evt) = events.next() => {
                if let AdapterEvent::DeviceAdded(addr) = evt {
                    if let Some(d) = inspect_device(&adapter, addr, &own_name, &mut logged_sd, &quiet).await {
                        // 去重主键 = 名字帧解出的设备名（对齐魅族互传 APK 的
                        // p3/c.equals：只比名字，地址/品牌/图标都不参与）。同一台
                        // 手机 BLE 随机地址轮换后，同名 → 归并成一条、新对象覆盖旧的。
                        // 前导字节（主广播 6B / 名字帧 [0:10]）不参与身份判断。
                        let key = d.name.clone();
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
    // 扫描结束汇总一次最终 MTA 列表（按设备名去重，和 UI 列表一致）。
    {
        let mut list: Vec<&FoundDevice> = devices.values().collect();
        list.sort_by(|a, b| b.rssi.cmp(&a.rssi).then_with(|| a.name.cmp(&b.name)));
        let summary: Vec<String> = list
            .iter()
            .map(|d| format!("{}[{}]({}dBm)", d.name, d.address, d.rssi))
            .collect();
        info!(
            "[CAP][SCAN-SUMMARY] 本轮发现 {} 台 MTA 设备: [{}]",
            list.len(),
            summary.join(", ")
        );
    }
    emit(&mut last_emit, &devices, &tx);
    Ok(())
}

/// 常驻扫描：与 `scan_devices` 同样的发现/过滤逻辑，但不设 deadline，
/// 由外部 stop 信号终止。设备列表每 1 秒推送一次（限流在 emit 内）。
async fn scan_devices_continuous(
    tx: async_channel::Sender<Vec<FoundDevice>>,
    err_tx: async_channel::Sender<String>,
    own_name: String,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    reset: std::sync::Arc<std::sync::atomic::AtomicBool>,
    quiet: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Result<()> {
    use std::sync::atomic::Ordering;

    let session = bluer::Session::new().await.context("连接 BlueZ 失败")?;
    let adapter = session
        .default_adapter()
        .await
        .context("找不到默认蓝牙适配器")?;
    if let Ok(false) = adapter.is_powered().await {
        adapter
            .set_powered(true)
            .await
            .context("打开蓝牙失败")?;
    }
    let filter = DiscoveryFilter {
        transport: DiscoveryTransport::Le,
        rssi: Some(-90),
        duplicate_data: true,
        ..Default::default()
    };
    adapter
        .set_discovery_filter(filter)
        .await
        .context("设置 BLE 发现过滤失败")?;
    info!("[SCAN] 常驻 BLE 发现已启动（own_name={own_name}）…");

    let events = adapter
        .discover_devices_with_changes()
        .await
        .context("启动 BLE 发现失败")?;
    futures_util::pin_mut!(events);

    // 顺序 = 本次扫描生命周期内的首次发现顺序；同名设备只更新内容、不改变位置。
    // 这样 UI 每 2 秒刷新时列表不会按 RSSI 跳动，用户能稳定选编号。
    let mut devices: Vec<FoundDevice> = Vec::new();
    let mut logged_sd: HashSet<String> = HashSet::new();
    let mut last_emit = std::time::Instant::now();
    let mut tick = tokio::time::interval(Duration::from_secs(1));

    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        if reset.swap(false, Ordering::SeqCst) {
            devices.clear();
            logged_sd.clear();
            let _ = tx.try_send(Vec::new()); // 通知接收端清空列表
            info!("[SCAN] 已清空设备列表，按新的发现顺序重新计数");
        }
        tokio::select! {
            // 用 match 包一层，显式处理 events 流结束（蓝牙关闭导致 discovery 终止）：
            // 若非 stop 请求，上报异常并退出，避免前端拿到永远不变的旧列表却无提示。
            maybe_evt = events.next() => {
                match maybe_evt {
                    Some(AdapterEvent::DeviceAdded(addr)) => {
                        if let Some(d) = inspect_device(&adapter, addr, &own_name, &mut logged_sd, &quiet).await {
                            let mut changed = false;
                            if let Some(existing) = devices.iter_mut().find(|x| x.name == d.name) {
                                if *existing != d { *existing = d; changed = true; }
                            } else {
                                devices.push(d); changed = true;
                            }
                            if changed { emit_continuous(&mut last_emit, &devices, &tx); }
                        }
                    }
                    Some(_) => {}
                    None => {
                        if !stop.load(Ordering::SeqCst) {
                            let _ = err_tx.try_send("蓝牙扫描已中止（可能蓝牙被关闭或设备断开），点击「刷新」重新开始扫描".into());
                        }
                        break;
                    }
                }
            }
            _ = tick.tick() => {
                emit_continuous(&mut last_emit, &devices, &tx);
            }
            _ = tx.closed() => break,
        }
    }

    drop(events);
    info!("[SCAN] 常驻 BLE 发现已停止");
    Ok(())
}

/// 常驻扫描的列表推送：保持首次发现顺序，不按 RSSI 重排。
fn emit_continuous(
    last: &mut std::time::Instant,
    devices: &[FoundDevice],
    tx: &async_channel::Sender<Vec<FoundDevice>>,
) {
    if last.elapsed() < Duration::from_millis(500) { return; }
    *last = std::time::Instant::now();
    match tx.try_send(devices.to_vec()) {
        Ok(()) => {}
        // 有界队列满 = 调用方暂时不读（发送阶段）：静默丢弃本次推送，
        // 不要误报"接收端已关闭"。恢复读取后下一批会带上完整累积列表。
        Err(async_channel::TrySendError::Full(_)) => {}
        Err(async_channel::TrySendError::Closed(_)) => {
            warn!("[SCAN] 常驻扫描接收端已关闭");
        }
    }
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
