//! MTA 广播：主广播(6B ServiceData) + 扫描响应(27B)
//!
//! # 为什么不用 bluer 的 Advertisement
//!
//! `bluer` 0.17.4 的 `adv::Advertisement` **没有暴露扫描响应字段**
//! （只定义了 `MaxScnRspLen` 常量，无法写入 `ScanResponseServiceData`）。
//! 而 MTA 的广播数据共 ~62 字节，超过 HCI 4.2 主广播 31 字节上限，必须拆两包。
//!
//! # 为什么用 zbus 而不是 dbus
//!
//! BlueZ 处理 `RegisterAdvertisement` 时会**向发起注册的那个连接**回调读取
//! 我们的 advertisement 对象属性。`dbus::blocking` 的同步 `method_call`
//! 会阻塞在同一连接上，无法同时应答该回调 → 实测报 "Did not receive a reply"。
//!
//! `zbus::Connection` 是 `Clone` 的、内置异步消息分发：同一连接既可发请求
//! 又能并发应答回调，正是本场景所需。
//!
//! # 27 字节扫描响应布局（真机实测）
//!
//! ```text
//! [0:10]  前缀，ASCII hex，如 "2ec757c4ed"
//! [10:25] 设备名 UTF-8，右补 0x00 到 15 字节
//! [25:27] 标志 0x00 0x01（bit0 = 支持 5GHz）
//! ```
//!
//! # 前置条件
//!
//! `ScanResponseServiceData` 需要 BlueZ 开启实验特性：
//! ```bash
//! # /etc/bluetooth/main.conf -> [General] Experimental = true
//! sudo systemctl restart bluetooth
//! ```

use anyhow::{anyhow, Context, Result};
use std::collections::HashMap;
use tracing::{debug, info, warn};
use zbus::zvariant::{ObjectPath, OwnedValue, Value};
use zbus::Connection;

use mta_rs_core::AdvProfile;

const BLUEZ: &str = "org.bluez";
const ADV_MANAGER_IFACE: &str = "org.bluez.LEAdvertisingManager1";
const ADV_PATH: &str = "/org/mta/advertisement0";

/// 主广播的 6 字节设备标识。
///
/// - 魅族格式（含本项目 `fixed`）：**设备 UUID hex 的前 6 个字符的 ASCII**。
///   设备 UUID 由 `device_id::local_device_id()` 提供（进程内静态的 `Uuid::new_v4()`，
///   与 `P2pInfo.id` / 分组 id 同源）。`local_addr` 参数保留仅为兼容旧 API。
/// - 小米格式：2B 魔数 + 4B 零（真机抓包 `2d3b 00 00 00 00`）。
pub fn make_main_service_data(_local_addr: &str, _profile: AdvProfile) -> Vec<u8> {
    crate::device_id::device_id_prefix().to_vec()
}

/// 扫描响应的 27 字节数据（名字帧）。
///
/// 布局（魅族互传 APK 逆向实证，接收端只 `String(v,10,15,UTF_8)` 读名字）：
///
/// | 下标 | 长度 | 内容 | 发送端 | 接收端 |
/// |------|------|------|--------|--------|
/// | 0–9  | 10   | UUID 去掉 `-` 后 hex 的第 7–16 字符 | 写 | 不读 |
/// | 10–24| 15   | 设备名 UTF-8，右补 0x00 | 写 | **读** |
/// | 25   | 1    | 恒 0（从未写） | 不写 | 不读 |
/// | 26   | 1    | 固定 `0x01` | 写 | 不读 |
///
/// 本项目固定按设备级id 切分：前 10 字节取 UUID hex 的第 7–16 字符，与主广播 6B
/// （前 6 位）拼成完整设备级id，对齐魅族 APK 实证。
pub fn make_scan_service_data(name: &str, _local_addr: &str, _profile: AdvProfile) -> Vec<u8> {
    let mut out = Vec::with_capacity(27);
    // arraycopy(uuidHex, 6, buf, 0, 10) = UUID hex 第 7–16 字符。
    out.extend_from_slice(&crate::device_id::device_id_name_prefix());

    // 10–24：设备名 UTF-8，按 UTF-8 边界截断到 15 字节，右补 0x00。
    let mut name_bytes = mta_rs_core::truncate_device_name(name).into_bytes();
    while name_bytes.len() < 15 {
        name_bytes.push(0x00);
    }
    out.extend_from_slice(&name_bytes);

    // 25：恒 0（接收端不读）；26：固定 0x01。
    out.extend_from_slice(&[0x00, 0x01]);
    debug_assert_eq!(out.len(), 27);
    out
}

/// advertisement 对象的实现。
///
/// 属性类型必须与 BlueZ 期望的完全一致：`ServiceData` /
/// `ScanResponseServiceData` 是 `a{sv}`，value 是 variant 包裹的 `ay`。
/// 若声明成 `a{say}`（`HashMap<String, Vec<u8>>`），BlueZ 解析时
/// 在 dict entry 的 value 上取不到 `DBUS_TYPE_VARIANT`，直接返回
/// `Failed to parse advertisement`。
///
/// **不要实现 `LocalName` 属性**：BlueZ 5.82 的 `generate_scan_rsp()` 会把
/// LocalName 再拼进扫描响应（`bt_ad_add_name`），而我们的 27 字节扫描数据
/// 已经用满 31 字节上限（1 len + 1 type + 2 字节 16-bit UUID + 27 data），
/// 拼接后超长 → `bt_ad_generate()` 返回 NULL，随后 bluetoothd 直接重启
/// （NoReply / Failed to register advertisement）。
/// 设备名本来就在扫描数据第 10..25 字节里，所以不设 LocalName 不影响发送端显示。
struct Advertisement {
    main_data: Vec<u8>,
    scan_data: Vec<u8>,
    profile: AdvProfile,
    main_uuid: String,
    scan_uuid: String,
}

/// 把一个 `ay` 包成 variant，用于 `a{sv}` 的 value。
fn sv(bytes: Vec<u8>) -> OwnedValue {
    Value::from(bytes).try_into().expect("ay -> variant")
}

#[zbus::interface(name = "org.bluez.LEAdvertisement1")]
impl Advertisement {
    #[zbus(property, name = "Type")]
    fn adv_type(&self) -> String {
        "peripheral".to_string()
    }

    #[zbus(property, name = "ServiceUUIDs")]
    fn service_uuids(&self) -> Vec<String> {
        self.profile.service_uuids()
    }

    #[zbus(property, name = "Discoverable")]
    fn discoverable(&self) -> bool {
        true
    }

    #[zbus(property, name = "ServiceData")]
    fn service_data(&self) -> HashMap<String, OwnedValue> {
        HashMap::from([(self.main_uuid.clone(), sv(self.main_data.clone()))])
    }

    #[zbus(property, name = "ScanResponseServiceData")]
    fn scan_response_service_data(&self) -> HashMap<String, OwnedValue> {
        HashMap::from([(self.scan_uuid.clone(), sv(self.scan_data.clone()))])
    }

    #[zbus(name = "Release")]
    fn release(&self) {
        info!("BlueZ 调用 Release()");
    }
}

/// 启动时主动清理本应用上次遗留的广播客户端。
///
/// BlueZ 只容忍有限个 `LEAdvertisement1` 客户端；上次进程被 kill（无 SIGTERM
/// handler）时 D-Bus 断连，BlueZ 通常会回收，但偶发会卡住 `ActiveInstances`。
/// 这里只注销**我们自己的对象路径**（`/org/mta/advertisement0`，即上一实例
/// 注册的同一路径），不会碰系统里其他应用注册的广播。
///
/// 注销后等一小段时间让 BlueZ 释放槽位，避免紧接着的注册撞上
/// `Maximum advertisements reached`。返回是否确实注销了一个旧实例。
pub async fn cleanup_stale(conn: &Connection) -> bool {
    let adapter = match crate::bluez::adapter_path() {
        Ok(p) => p,
        Err(e) => {
            warn!("[ADV] 清理残留广播：找不到蓝牙适配器: {e}");
            return false;
        }
    };
    let proxy = match zbus::Proxy::new(conn, BLUEZ, adapter, ADV_MANAGER_IFACE).await {
        Ok(p) => p,
        Err(e) => {
            warn!("[ADV] 清理残留广播：连不上 LEAdvertisingManager1: {e}");
            return false;
        }
    };
    let path = match ObjectPath::try_from(ADV_PATH) {
        Ok(p) => p,
        Err(e) => {
            warn!("[ADV] 清理残留广播：无效对象路径: {e}");
            return false;
        }
    };
    let r: Result<(), zbus::Error> = proxy.call("UnregisterAdvertisement", &(path,)).await;
    let removed = match r {
        Ok(()) => {
            info!("[ADV] 已注销上次遗留的广播实例（{ADV_PATH}）");
            // 让 BlueZ 释放槽位（沿用 reregister 的经验值）。
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            true
        }
        Err(e) => {
            // 没有旧实例属正常，debug 级即可；info 级不刷屏。
            debug!("[ADV] 无旧广播实例可清理（{}）", e);
            false
        }
    };
    // 顺手摘掉上次进程可能遗留在本连接上的 D-Bus 对象。
    if let Err(e) = conn.object_server().remove::<Advertisement, _>(ADV_PATH).await {
        debug!("[ADV] 移除旧 advertisement 对象失败（忽略）: {e}");
    }
    removed
}

/// 已注册的广播句柄，drop 时自动注销。
pub struct AdvertisementGuard {
    conn: Connection,
    local_addr: String,
    device_name: String,
    profile: AdvProfile,
    unregistered: bool,
}

impl AdvertisementGuard {
    pub async fn unregister(&mut self) -> Result<()> {
        if self.unregistered {
            return Ok(());
        }
        let adapter = crate::bluez::adapter_path()?;
        let proxy = match zbus::Proxy::new(&self.conn, BLUEZ, adapter, ADV_MANAGER_IFACE).await {
            Ok(proxy) => proxy,
            Err(e) => {
                warn!("[ADV] 注销广播失败：连接 LEAdvertisingManager1 失败: {e}");
                return Err(e.into());
            }
        };
        let path = match ObjectPath::try_from(ADV_PATH) {
            Ok(path) => path,
            Err(e) => {
                warn!("[ADV] 注销广播失败：无效对象路径: {e}");
                return Err(e.into());
            }
        };
        match proxy.call::<_, _, ()>("UnregisterAdvertisement", &(path,)).await {
            Ok(()) => {
                self.unregistered = true;
                info!("广播已注销，实例已释放");
                Ok(())
            }
            Err(e) => {
                warn!("[ADV] 注销广播失败: {e}");
                Err(anyhow!("UnregisterAdvertisement 失败: {e}"))
            }
        }
    }

    /// 适配器重新上电后的校验 + 重注册。
    ///
    /// BlueZ 断电时**不会**注销 advertisement 客户端（`ActiveInstances` 保持不变），
    /// 上电时 `btd_adv_manager_refresh()` 会尝试恢复发射。这里再做一次显式校验：
    /// 先用我们自己的对象路径调用 `UnregisterAdvertisement`（若已不存在则忽略
    /// `DoesNotExist`），再重新走一遍 `register_advertisement`。这样即使
    /// `ActiveInstances` 显示 1，也能保证这个实例确实属于当前连接、并且配置是最新的。
    pub async fn reregister(&mut self) -> Result<()> {
        if !self.unregistered {
            let adapter = crate::bluez::adapter_path()?;
            let proxy = zbus::Proxy::new(&self.conn, BLUEZ, adapter, ADV_MANAGER_IFACE).await?;
            let path = ObjectPath::try_from(ADV_PATH)?;
            let r: Result<(), zbus::Error> = proxy
                .call("UnregisterAdvertisement", &(path,))
                .await;
            match r {
                Ok(()) => info!("[ADV] 上电校验：旧实例已注销，准备重新注册"),
                Err(e) if e.to_string().contains("DoesNotExist") => {
                    info!("[ADV] 上电校验：无旧实例（DoesNotExist），直接注册")
                }
                Err(e) => warn!("[ADV] 上电校验：注销旧实例失败（仍尝试注册）: {e}"),
            }
            self.unregistered = true;
        }

        // 给 BlueZ 一点时间释放槽位，避免紧接着的注册撞上 "Maximum advertisements reached"。
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;

        *self = register_advertisement(
            &self.conn,
            &self.local_addr,
            self.profile,
            &self.device_name,
        )
        .await?;
        Ok(())
    }

    /// 更新发送端看到的名称，并立即重注册广播。
    pub async fn set_device_name(&mut self, name: &str) -> Result<()> {
        if self.device_name == name {
            return Ok(());
        }
        self.device_name = name.to_string();
        self.reregister().await
    }
}

/// 注册 MTA 广播（主广播 + 扫描响应）。
///
/// 复用调用方的 D-Bus 连接：GATT 和广播必须由同一个客户端注册，
/// 分成两个进程/连接时 BlueZ 会让广播起不来（`ActiveInstances=0`）。
pub async fn register_advertisement(
    conn: &Connection,
    local_addr: &str,
    profile: AdvProfile,
    device_name: &str,
) -> Result<AdvertisementGuard> {
    let main_data = make_main_service_data(local_addr, profile);
    let scan_data = make_scan_service_data(device_name, local_addr, profile);
    let (main_uuid, scan_uuid) = profile.effective_sd_uuids(local_addr);

    info!("[ADV] profile = {} ; ServiceUUIDs = {:?}", profile.name(), profile.service_uuids());
    info!("主广播 ServiceData {} ({}) = {:?}", main_uuid, main_data.len(), main_data);
    info!(
        "扫描响应 ScanResponseServiceData {} ({}) = {}",
        scan_uuid,
        scan_data.len(),
        scan_data.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );

    // 用 zbus 的 ObjectServer 导出对象；Connection 是 Clone 的，
    // 同一连接既能发请求，也能并发应答 BlueZ 的属性回调。
    conn.object_server()
        .at(ObjectPath::try_from(ADV_PATH)?, Advertisement {
            main_data,
            scan_data,
            profile,
            main_uuid: main_uuid.to_string(),
            scan_uuid: scan_uuid.to_string(),
        })
        .await
        .context("导出 advertisement 对象失败")?;

    let adapter = crate::bluez::adapter_path()?;
    let proxy = zbus::Proxy::new(conn, BLUEZ, adapter, ADV_MANAGER_IFACE)
        .await
        .context("创建 LEAdvertisingManager1 代理失败")?;

    let path = ObjectPath::try_from(ADV_PATH)?;
    let options: HashMap<String, OwnedValue> = HashMap::new();
    let result: Result<(), zbus::Error> = proxy
        .call("RegisterAdvertisement", &(path, options))
        .await;

    match result {
        Ok(()) => {
            info!("广播注册成功（主广播 + 扫描响应）");
            Ok(AdvertisementGuard {
                conn: conn.clone(),
                local_addr: local_addr.to_string(),
                device_name: device_name.to_string(),
                profile,
                unregistered: false,
            })
        }
        Err(e) => {
            let msg = e.to_string();
            let hint = if msg.contains("NoReply") {
                "（bluetoothd 刚被上个广播请求搞挂、正在重启。等 3~5 秒重试，\
                 或 sudo systemctl restart bluetooth 后立刻重试）"
            } else if msg.contains("ShuttingDown") || msg.contains("shutting down") {
                "（系统正在关机/重启，无需处理）"
            } else if msg.contains("Maximum advertisements") {
                "（广播槽被占：已从应用内清理过残留实例；\
                 请在系统设置里关闭蓝牙再打开）"
            } else if msg.contains("Failed") {
                "（先在系统设置里关闭蓝牙再打开，程序会自动重试；\
                 仍失败可点通知里的「重置蓝牙」按钮，\
                 或手动执行 sudo systemctl restart bluetooth）"
            } else {
                ""
            };
            Err(anyhow!("RegisterAdvertisement 失败: {msg}{hint}"))
        }
    }
}

/// 确保适配器可发现/可连接。
///
/// `Connectable` 是只读派生属性：只有设 `Discoverable=true` 才会连带打开，
/// 否则发送端能扫到却连不上。
pub async fn ensure_connectable(conn: &Connection) -> Result<()> {
    let adapter = crate::bluez::adapter_path()?;
    let proxy = zbus::Proxy::new(conn, BLUEZ, adapter, "org.bluez.Adapter1").await?;

    // 不修改系统级 Pairable：它是 org.bluez.Adapter1 的全局属性，所有蓝牙客户端共用。
    // 强行设为 true 会覆盖用户/系统设的不可配对状态；实测 MTA 文件收发不依赖此值
    // （Pairable=true/false 下红米与魅族都能完成 GATT 读写与文件传输，见 TODO.md 实验节）。
    for (name, val) in [
        ("Powered", true),
        ("Discoverable", true),
    ] {
        let r: Result<(), zbus::fdo::Error> = proxy
            .set_property(name, val)
            .await;
        if let Err(e) = r {
            warn!("设置 {name}=true 失败: {e}");
        }
    }

    tokio::time::sleep(std::time::Duration::from_millis(500)).await;

    match proxy.get_property::<bool>("Discoverable").await {
        Ok(on) => {
            info!("适配器 Discoverable = {on}");
            if !on {
                warn!("Discoverable 仍为 false —— 发送端可能能扫到但无法连接");
            }
        }
        Err(e) => warn!("读取 Discoverable 失败: {e}"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 扫描响应固定按设备级id 切分；复刻 profile 已移除。
    #[test]
    fn scan_data_layout_uses_device_id() {
        let mac = "C0:B5:D7:59:0F:D0";
        let data = make_scan_service_data("MTA-Debian", mac, AdvProfile::Fixed);
        assert_eq!(data.len(), 27);
        assert_eq!(&data[..10], &crate::device_id::device_id_name_prefix());
        assert_eq!(&data[10..20], b"MTA-Debian");
        assert_eq!(&data[25..27], &[0x00, 0x01]);
    }

    /// fixed（本机默认）名字帧：前 10 字节 = 设备 ID 第 7–16 字符，
    /// 与主广播 6B 拼成完整设备 ID；名称 15B 右补零、25 恒 0、26 恒 01。
    #[test]
    fn fixed_scan_data_uses_device_id_chars_7_to_16() {
        let mac = "C0:B5:D7:59:0F:D0";
        let id = crate::device_id::local_device_id();
        let data = make_scan_service_data("MTA-Debian", mac, AdvProfile::Fixed);

        assert_eq!(data.len(), 27);
        assert_eq!(&data[..10], &crate::device_id::device_id_name_prefix());
        // 主广播 6B + 名字帧 10B = UUID hex 前 16 字符
        let main = make_main_service_data(mac, AdvProfile::Fixed);
        assert_eq!([&main[..], &data[..10]].concat(), id.as_bytes()[..16]);
        // 名称字段：UTF-8 右补 0 到 15 字节
        assert_eq!(&data[10..20], b"MTA-Debian");
        assert!(data[20..25].iter().all(|b| *b == 0));
        // 25 恒 0、26 固定 01
        assert_eq!(data[25], 0x00);
        assert_eq!(data[26], 0x01);
    }

    /// 主广播：UUID hex 前 6 字符 ASCII（设备级id 切分）。
    #[test]
    fn main_data_layout_uses_device_id() {
        let v = make_main_service_data("C0:B5:D7:59:0F:D0", AdvProfile::Fixed);
        assert_eq!(v, crate::device_id::device_id_prefix().to_vec());
    }

    /// 主广播 UUID 由 flags+brand 构造，与 MAC 无关；只放一个 128-bit UUID。
    #[test]
    fn sd_uuids_constructed_from_flags_and_brand() {
        let (f1, _) = AdvProfile::Fixed.effective_sd_uuids("C0:B5:D7:59:0F:D0");
        let (f2, _) = AdvProfile::Fixed.effective_sd_uuids("AA:BB:CC:DD:EE:FF");
        assert_eq!(f1, f2, "不依赖 MAC，不同 MAC 结果必须相同");
        // 默认 brand=0x00、flags 由能力探测决定（无探测时保守 0x02）
        assert_eq!(f1.to_string(), "00000200-0000-1000-8000-00805f9b34fb");
        assert_eq!(AdvProfile::Fixed.service_uuids().len(), 1);
    }
}
