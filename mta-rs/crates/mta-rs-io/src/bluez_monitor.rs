//! BlueZ 事件采集：注册一个自动接受的 Agent，让红米的"申请配对"能走完，
//! 并监听适配器属性变化（配对/可发现状态）。
//!
//! 仅在采集模式下启用，日志统一带 [CAP][BLUEZ] 前缀。

use anyhow::{Context, Result};
use futures_util::StreamExt;
use tracing::info;
use zbus::fdo::PropertiesProxy;
use zbus::zvariant::ObjectPath;
use zbus::{interface, Connection, Proxy};

const BLUEZ: &str = "org.bluez";
const AGENT_PATH: &str = "/org/mta/capture/agent0";

/// 自动接受配对请求的 Agent（NoInputNoOutput / Just Works）。
/// 每个回调都打日志，便于分析手机到底走了哪种配对方式。
pub struct CaptureAgent;

#[interface(name = "org.bluez.Agent1")]
impl CaptureAgent {
    fn release(&self) {
        info!("[CAP][BLUEZ-AGENT] Release()");
    }

    fn request_pin_code(&self, device: ObjectPath<'_>) -> String {
        info!("[CAP][BLUEZ-AGENT] RequestPinCode device={device} → 返回空 PIN");
        String::new()
    }

    fn display_pin_code(&self, device: ObjectPath<'_>, pincode: String) {
        info!("[CAP][BLUEZ-AGENT] DisplayPinCode device={device} pin={pincode}");
    }

    fn request_passkey(&self, device: ObjectPath<'_>) -> u32 {
        info!("[CAP][BLUEZ-AGENT] RequestPasskey device={device} → 返回 0");
        0
    }

    fn display_passkey(&self, device: ObjectPath<'_>, passkey: u32, entered: u16) {
        info!("[CAP][BLUEZ-AGENT] DisplayPasskey device={device} passkey={passkey:06} entered={entered}");
    }

    fn request_confirmation(&self, device: ObjectPath<'_>, passkey: u32) {
        info!("[CAP][BLUEZ-AGENT] RequestConfirmation device={device} passkey={passkey:06} → 自动确认");
    }

    fn request_authorization(&self, device: ObjectPath<'_>) {
        info!("[CAP][BLUEZ-AGENT] RequestAuthorization device={device} → 自动授权");
    }

    fn authorize_service(&self, device: ObjectPath<'_>, uuid: String) {
        info!("[CAP][BLUEZ-AGENT] AuthorizeService device={device} uuid={uuid} → 自动授权");
    }

    fn cancel(&self) {
        info!("[CAP][BLUEZ-AGENT] Cancel()");
    }
}

/// 注册自动接受配对 Agent，返回 guard（drop 时注销）。
pub async fn register_capture_agent(conn: &Connection) -> Result<AgentGuard> {
    conn.object_server()
        .at(ObjectPath::try_from(AGENT_PATH)?, CaptureAgent)
        .await
        .context("导出 Agent 对象失败")?;

    let proxy = Proxy::new(conn, BLUEZ, "/org/bluez", "org.bluez.AgentManager1")
        .await
        .context("创建 AgentManager1 代理失败")?;
    // NoInputNoOutput = Just Works，无需 PIN
    let r: Result<(), zbus::Error> = proxy
        .call("RegisterAgent", &(ObjectPath::try_from(AGENT_PATH)?, "NoInputNoOutput".to_string()))
        .await;
    match r {
        Ok(()) => info!("[CAP][BLUEZ-AGENT] 已注册自动接受 Agent (NoInputNoOutput)"),
        Err(e) => return Err(anyhow::anyhow!("RegisterAgent 失败: {e}")),
    }

    let _: Result<(), zbus::Error> = proxy
        .call("RequestDefaultAgent", &(ObjectPath::try_from(AGENT_PATH)?,))
        .await;

    Ok(AgentGuard { conn: conn.clone() })
}

pub struct AgentGuard {
    conn: Connection,
}

impl Drop for AgentGuard {
    fn drop(&mut self) {
        let conn = self.conn.clone();
        tokio::spawn(async move {
            if let Ok(proxy) = Proxy::new(&conn, BLUEZ, "/org/bluez", "org.bluez.AgentManager1").await {
                let _: Result<(), zbus::Error> = proxy
                    .call("UnregisterAgent", &(ObjectPath::try_from(AGENT_PATH).unwrap(),))
                    .await;
                info!("[CAP][BLUEZ-AGENT] 已注销 Agent");
            }
        });
    }
}

/// 监听适配器属性（Discoverable / Pairable / Powered）变化，
/// 用与 service.rs 相同的 PropertiesProxy（已验证可用）。
pub async fn monitor_bluez_events(conn: Connection) -> Result<()> {
    let adapter = crate::bluez::adapter_path()?;
    let proxy = PropertiesProxy::builder(&conn)
        .destination(BLUEZ)?
        .path(adapter)?
        .build()
        .await?;
    let mut stream = proxy.receive_properties_changed().await?;
    tokio::spawn(async move {
        while let Some(sig) = stream.next().await {
            if let Ok(args) = sig.args() {
                if args.interface_name().as_str() == "org.bluez.Adapter1" {
                    let changed = args.changed_properties();
                    let watch = ["Discoverable", "Pairable", "Powered", "PairableTimeout"];
                    let touched: Vec<&str> = watch
                        .iter()
                        .copied()
                        .filter(|k| changed.contains_key(*k))
                        .collect();
                    if !touched.is_empty() {
                        let vals: Vec<String> = touched
                            .iter()
                            .filter_map(|k| changed.get(*k).map(|v| format!("{k}={v:?}")))
                            .collect();
                        info!("[CAP][BLUEZ-ADAPTER] {}", vals.join(" "));
                    }
                }
            }
        }
    });

    info!("[CAP][BLUEZ] 已订阅 BlueZ 适配器属性变化");
    Ok(())
}
