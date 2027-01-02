//! MTA GATT server（GATT application）：
//!
//! ```text
//! Service          00009955-0000-1000-8000-00805f9b34fb
//!   CHAR_STATUS    00009954-...  read   -> DeviceInfo JSON
//!   CHAR_P2P       00009953-...  write  <- P2pInfo JSON
//! ```
//!
//! 用 zbus 直接导出 D-Bus 对象（`org.bluez.GattService1` /
//! `org.bluez.GattCharacteristic1` + `org.freedesktop.DBus.ObjectManager`），
//! 这样可以和广播共用同一个 D-Bus 连接 —— BlueZ 要求 GATT 与广播由同一
//! 客户端注册，否则广播起不来。
//!
//! `CHAR_P2P` 收到的内容通过 mpsc 发给主循环，由上层决定后续（连热点、WSS）。

use anyhow::{Context, Result};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;
use tracing::{info, warn};
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

use mta_rs_core::{CHAR_P2P_UUID, CHAR_STATUS_UUID, SERVICE_UUID};

pub const APP_PATH: &str = "/org/mta/app";
pub const SERVICE_PATH: &str = "/org/mta/app/service0";
pub const CHAR_STATUS_PATH: &str = "/org/mta/app/service0/char0";
pub const CHAR_P2P_PATH: &str = "/org/mta/app/service0/char1";

const BLUEZ: &str = "org.bluez";
const GATT_MANAGER_IFACE: &str = "org.bluez.GattManager1";

fn path(p: &str) -> OwnedObjectPath {
    OwnedObjectPath::try_from(p).expect("static object path")
}

fn variant<T>(v: T) -> OwnedValue
where
    T: Into<Value<'static>>,
{
    v.into().try_into().expect("value -> variant")
}

/// 加密接收的会话密钥：发送端读 `CHAR_STATUS` 时在此生成临时 P-256 密钥对，
/// 公钥写入 DeviceInfo.key；随后发送端写 `CHAR_P2P` 时用留存的私钥解密。
/// None = 未开启加密接收（明文模式）。
pub type SessionSecret = Arc<Mutex<Option<p256::ecdh::EphemeralSecret>>>;

/// 从 BlueZ GATT 读/写 options 的 `device` 对象路径中解析出的发送端 BLE MAC。
/// 路径形如 `/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF`。
pub type PeerMac = Arc<Mutex<Option<String>>>;

fn peer_mac_from_options(options: &HashMap<String, OwnedValue>) -> Option<String> {
    let value = options.get("device")?;
    let path = OwnedObjectPath::try_from(value.clone()).ok()?;
    let node = path.as_str().rsplit('/').next()?;
    let tail = node.strip_prefix("dev_")?;
    let octets: Vec<&str> = tail.split('_').collect();
    if octets.len() != 6
        || octets
            .iter()
            .any(|o| o.len() != 2 || !o.chars().all(|c| c.is_ascii_hexdigit()))
    {
        return None;
    }
    Some(
        octets
            .iter()
            .map(|o| o.to_ascii_lowercase())
            .collect::<Vec<_>>()
            .join(":"),
    )
}

fn remember_peer(peer_mac: &PeerMac, options: &HashMap<String, OwnedValue>) {
    let Some(mac) = peer_mac_from_options(options) else {
        return;
    };
    let changed = match peer_mac.lock() {
        Ok(mut guard) => {
            let changed = guard.as_deref() != Some(mac.as_str());
            if changed {
                *guard = Some(mac.clone());
            }
            changed
        }
        Err(_) => false,
    };
    if changed {
        info!("[GATT] 已识别发送端 BLE MAC: {mac}");
    }
}

/// DeviceInfo：默认明文（无 `key`）；开启加密接收时附带本端临时公钥 `key`。
fn device_info_json(local_mac: &str, encrypt_receive: bool, secret: &SessionSecret) -> Vec<u8> {
    let payload = if encrypt_receive {
        let (sk, pk_b64) = crate::crypto::keypair();
        if let Ok(mut guard) = secret.lock() {
            *guard = Some(sk);
        }
        format!("{{\"state\":0,\"mac\":\"{local_mac}\",\"key\":\"{pk_b64}\"}}")
    } else {
        format!("{{\"state\":0,\"mac\":\"{local_mac}\"}}")
    };
    info!("[CAP][GATT-READ][CHAR_STATUS {CHAR_STATUS_UUID}] 发送端读取状态 → 返回: {payload}");
    payload.into_bytes()
}

/// CHAR_STATUS（只读）。
pub struct StatusCharacteristic {
    pub local_mac: String,
    pub encrypt_receive: bool,
    pub secret: SessionSecret,
    pub peer_mac: PeerMac,
}

#[zbus::interface(name = "org.bluez.GattCharacteristic1")]
impl StatusCharacteristic {
    #[zbus(property, name = "UUID")]
    fn uuid(&self) -> String {
        CHAR_STATUS_UUID.to_string()
    }

    #[zbus(property, name = "Service")]
    fn service(&self) -> OwnedObjectPath {
        path(SERVICE_PATH)
    }

    #[zbus(property, name = "Flags")]
    fn flags(&self) -> Vec<String> {
        vec!["read".to_string()]
    }

    #[zbus(name = "ReadValue")]
    fn read_value(&self, options: HashMap<String, OwnedValue>) -> Vec<u8> {
        remember_peer(&self.peer_mac, &options);
        device_info_json(&self.local_mac, self.encrypt_receive, &self.secret)
    }
}

/// CHAR_P2P（只写）：发送端下发 P2pInfo JSON。
pub struct P2pCharacteristic {
    pub tx: UnboundedSender<Vec<u8>>,
    /// 加密接收时用于解密的会话私钥（与 StatusCharacteristic 共享）。
    pub secret: SessionSecret,
    pub peer_mac: PeerMac,
}

#[zbus::interface(name = "org.bluez.GattCharacteristic1")]
impl P2pCharacteristic {
    #[zbus(property, name = "UUID")]
    fn uuid(&self) -> String {
        CHAR_P2P_UUID.to_string()
    }

    #[zbus(property, name = "Service")]
    fn service(&self) -> OwnedObjectPath {
        path(SERVICE_PATH)
    }

    #[zbus(property, name = "Flags")]
    fn flags(&self) -> Vec<String> {
        vec!["write".to_string(), "write-without-response".to_string()]
    }

    #[zbus(name = "WriteValue")]
    fn write_value(&self, value: Vec<u8>, options: HashMap<String, OwnedValue>) {
        remember_peer(&self.peer_mac, &options);
        // ===== [CAP] 采集点：CHAR_P2P 原始写入 =====
        // 这是发送端下发的 P2pInfo，可能带前导字节、可能是密文、可能含未知字段。
        info!(
            "[CAP][GATT-WRITE][CHAR_P2P {CHAR_P2P_UUID}] ===== 收到 {} 字节 =====",
            value.len()
        );
        info!("[CAP][GATT-WRITE][CHAR_P2P] 原始 HEX = {}", crate::capture::hex(&value));
        info!("[CAP][GATT-WRITE][CHAR_P2P] 原始 UTF-8(不可见字符→.) = {}", crate::capture::printable(&value));
        info!("[CAP][GATT-WRITE][CHAR_P2P] D-Bus options = {:?}", options.keys().collect::<Vec<_>>());

        // 尝试从第一个 `{` 开始截出 JSON（真机已知有前导字节的情况）
        let text_full = String::from_utf8_lossy(&value).to_string();
        let json_start = text_full.find('{').unwrap_or(0);
        let text = &text_full[json_start..];
        info!("[CAP][GATT-WRITE][CHAR_P2P] 截出 JSON(从首个 '{{') = {text}");

        // 解析所有字段（含未知字段）逐项展示；带 key 时用留存的私钥解密。
        let mut forward = value.clone();
        match serde_json::from_str::<serde_json::Value>(text) {
            Ok(v) => {
                let has_key = v.get("key").and_then(|k| k.as_str()).map(|s| !s.is_empty()).unwrap_or(false);
                if has_key {
                    let sk = self.secret.lock().ok().and_then(|mut g| g.take());
                    match sk {
                        Some(sk) => match crate::crypto::decrypt_p2p_info(&v, sk) {
                            Ok(plain) => {
                                info!("[CAP][GATT-WRITE][CHAR_P2P] 加密模式 → 已解密 ssid/psk/mac");
                                forward = serde_json::to_vec(&plain).unwrap_or(forward);
                            }
                            Err(e) => warn!("[CAP][GATT-WRITE][CHAR_P2P] 解密失败: {e:#}（转发原文）"),
                        },
                        None => warn!("[CAP][GATT-WRITE][CHAR_P2P] 带 key 但本端无会话私钥（未开启加密接收或发送端未读 CHAR_STATUS）"),
                    }
                } else {
                    info!("[CAP][GATT-WRITE][CHAR_P2P] 无 key → 明文模式");
                }
            }
            Err(e) => {
                warn!("[CAP][GATT-WRITE][CHAR_P2P] JSON 解析失败: {e}（原文已完整记录）");
            }
        }

        if let Err(e) = self.tx.send(forward) {
            warn!("转发 CHAR_P2P 失败: {e}");
        }
    }
}

/// Service 对象。
pub struct MtaService {}

#[zbus::interface(name = "org.bluez.GattService1")]
impl MtaService {
    #[zbus(property, name = "UUID")]
    fn uuid(&self) -> String {
        SERVICE_UUID.to_string()
    }

    #[zbus(property, name = "Primary")]
    fn primary(&self) -> bool {
        true
    }

    #[zbus(property, name = "Characteristics")]
    fn characteristics(&self) -> Vec<OwnedObjectPath> {
        vec![path(CHAR_STATUS_PATH), path(CHAR_P2P_PATH)]
    }
}

/// `org.freedesktop.DBus.ObjectManager`：BlueZ 注册应用时先调
/// `GetManagedObjects` 拿全部对象/属性。
pub struct GattAppRoot {
    objects: HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>,
}

#[zbus::interface(name = "org.freedesktop.DBus.ObjectManager")]
impl GattAppRoot {
    #[zbus(name = "GetManagedObjects")]
    fn get_managed_objects(
        &self,
    ) -> HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>> {
        self.objects.clone()
    }
}

/// 已注册的 GATT application，可显式注销。
pub struct GattGuard {
    conn: zbus::Connection,
}

impl GattGuard {
    pub async fn unregister(&self) -> Result<()> {
        let adapter = crate::bluez::adapter_path()?;
        let proxy = zbus::Proxy::new(&self.conn, BLUEZ, adapter, GATT_MANAGER_IFACE).await?;
        let app = path(APP_PATH);
        let r: Result<(), zbus::Error> = proxy
            .call("UnregisterApplication", &(app,))
            .await;
        match r {
            Ok(()) => {
                info!("GATT application 已注销");
                Ok(())
            }
            // 旧版本误把 object path 当字符串（`s`）传，BlueZ 会报 UnknownMethod
            // 并残留 GATT 注册；这里按正确类型（`o`）重试一次清理。
            Err(e) if e.to_string().contains("UnknownMethod") => {
                warn!("[GATT] UnregisterApplication 首次失败，重试一次: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                let r: Result<(), zbus::Error> = proxy
                    .call("UnregisterApplication", &(path(APP_PATH),))
                    .await;
                match r {
                    Ok(()) => {
                        info!("GATT application 已注销");
                        Ok(())
                    }
                    Err(e) => Err(anyhow::anyhow!("UnregisterApplication 失败: {e}")),
                }
            }
            Err(e) => Err(anyhow::anyhow!("UnregisterApplication 失败: {e}")),
        }
    }
}

/// 注册 GATT application，返回收到 P2P 数据的接收端。
pub async fn register_gatt(
    conn: &zbus::Connection,
    local_mac: &str,
    encrypt_receive: bool,
) -> Result<(
    GattGuard,
    tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    PeerMac,
)> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let secret: SessionSecret = Arc::new(Mutex::new(None));
    let peer_mac: PeerMac = Arc::new(Mutex::new(None));

    // 1. 导出各对象
    let server = conn.object_server();
    server
        .at(path(APP_PATH), GattAppRoot { objects: managed_objects() })
        .await
        .context("导出 ObjectManager 失败")?;
    server
        .at(path(SERVICE_PATH), MtaService {})
        .await
        .context("导出 GattService1 失败")?;
    server
        .at(
            path(CHAR_STATUS_PATH),
            StatusCharacteristic {
                local_mac: local_mac.to_string(),
                encrypt_receive,
                secret: secret.clone(),
                peer_mac: peer_mac.clone(),
            },
        )
        .await
        .context("导出 CHAR_STATUS 失败")?;
    server
        .at(
            path(CHAR_P2P_PATH),
            P2pCharacteristic {
                tx,
                secret,
                peer_mac: peer_mac.clone(),
            },
        )
        .await
        .context("导出 CHAR_P2P 失败")?;

    // 2. 注册到 BlueZ。路径参数必须是 D-Bus object path（`o`），不能用字符串
    //    （`s` 会报 UnknownMethod）；BlueZ 随后回调本连接的 GetManagedObjects
    //    读取全部导出对象，返回空集合会报 `No object received`。
    let adapter = crate::bluez::adapter_path()?;
    let proxy = zbus::Proxy::new(conn, BLUEZ, adapter, GATT_MANAGER_IFACE)
        .await
        .context("创建 GattManager1 代理失败")?;
    let options: HashMap<String, OwnedValue> = HashMap::new();
    let app = path(APP_PATH);
    let r: Result<(), zbus::Error> = proxy
        .call("RegisterApplication", &(app, options))
        .await;
    match r {
        Ok(()) => info!(
            "GATT application 注册成功（service {SERVICE_UUID} | CHAR_STATUS(读) {CHAR_STATUS_UUID} | CHAR_P2P(写) {CHAR_P2P_UUID}）"
        ),
        Err(e) => {
            return Err(anyhow::anyhow!(
                "RegisterApplication 失败: {e}（先尝试 systemctl try-restart bluetooth 再试）"
            ))
        }
    }

    Ok((
        GattGuard {
            conn: conn.clone(),
        },
        rx,
        peer_mac,
    ))
}

fn managed_objects() -> HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>> {
    let mut objects = HashMap::new();

    let mut service_props = HashMap::new();
    service_props.insert("UUID".to_string(), variant(SERVICE_UUID.to_string()));
    service_props.insert("Primary".to_string(), variant(true));
    service_props.insert(
        "Characteristics".to_string(),
        variant(vec![path(CHAR_STATUS_PATH), path(CHAR_P2P_PATH)]),
    );
    objects.insert(
        path(SERVICE_PATH),
        HashMap::from([("org.bluez.GattService1".to_string(), service_props)]),
    );

    let mut status_props = HashMap::new();
    status_props.insert("UUID".to_string(), variant(CHAR_STATUS_UUID.to_string()));
    status_props.insert(
        "Service".to_string(),
        variant(ObjectPath::try_from(SERVICE_PATH).expect("path")),
    );
    status_props.insert("Flags".to_string(), variant(vec!["read".to_string()]));
    objects.insert(
        path(CHAR_STATUS_PATH),
        HashMap::from([("org.bluez.GattCharacteristic1".to_string(), status_props)]),
    );

    let mut p2p_props = HashMap::new();
    p2p_props.insert("UUID".to_string(), variant(CHAR_P2P_UUID.to_string()));
    p2p_props.insert(
        "Service".to_string(),
        variant(ObjectPath::try_from(SERVICE_PATH).expect("path")),
    );
    p2p_props.insert(
        "Flags".to_string(),
        variant(vec![
            "write".to_string(),
            "write-without-response".to_string(),
        ]),
    );
    objects.insert(
        path(CHAR_P2P_PATH),
        HashMap::from([("org.bluez.GattCharacteristic1".to_string(), p2p_props)]),
    );

    objects
}
