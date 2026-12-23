//! root 特权 helper：蓝牙广播/GATT 复位。
//!
//! 设计目标：替代 GUI 里裸跑的 `pkexec systemctl restart bluetooth`。
//! 复位动作按代价从低到高分级，尽量不动用户的其他蓝牙设备：
//!
//!   1. 注销 MTA 自己的 GATT application（`/org/mta/app`）和 advertisement
//!      （`/org/mta/advertisement0`）——只碰本应用路径，不碰其他应用。
//!   2. 若广播实例仍被占用，检查 BlueZ 健康；必要时才
//!      `systemctl try-restart bluetooth`（不启动未运行的服务）。
//!
//! 调用方授权：D-Bus 方法从消息头拿调用方唯一名，用 `pkcheck -s` 经 polkit
//! 校验，action 默认 `auth_admin_keep`（系统认证代理弹窗，成功授权短时间保留）。
//! polkit 不可用时直接拒绝，不降级放行。

use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result};
use tracing::{info, warn};
use zbus::interface;
use zbus::message::Header;

const DBUS_NAME: &str = "io.github.mta_rs.BluetoothReset";
const DBUS_PATH: &str = "/io/github/mta_rs/BluetoothReset";
const POLKIT_ACTION: &str = "io.github.mta_rs.bluetooth_reset";

const BLUEZ: &str = "org.bluez";
const ADV_MANAGER_IFACE: &str = "org.bluez.LEAdvertisingManager1";
const GATT_MANAGER_IFACE: &str = "org.bluez.GattManager1";
const ADV_PATH: &str = "/org/mta/advertisement0";
const APP_PATH: &str = "/org/mta/app";

struct BtHelper;

#[interface(name = "io.github.mta_rs.BluetoothReset")]
impl BtHelper {
    /// 复位蓝牙（供 GUI 用户点击触发）。
    /// 返回人类可读的摘要，说明实际执行了哪些动作。
    async fn reset(&self, #[zbus(header)] header: Header<'_>) -> zbus::fdo::Result<String> {
        let sender = header
            .sender()
            .ok_or_else(|| zbus::fdo::Error::Failed("无法确定 D-Bus 调用方".into()))?
            .to_string();
        authorize(&sender).map_err(|e| {
            warn!("[BT-HELPER] 拒绝 {sender} 的复位请求: {e}");
            zbus::fdo::Error::AccessDenied(e.to_string())
        })?;
        info!("[BT-HELPER] {sender} 授权通过，开始复位");

        let summary = reset_inner()
            .await
            .map_err(|e| zbus::fdo::Error::Failed(format!("{e:#}")))?;
        info!("[BT-HELPER] 复位完成: {summary}");
        Ok(summary)
    }
}

/// 按候选顺序找外部可执行文件：优先 PATH，再补 Debian/usrmerge 的 /usr/bin、/usr/sbin、/sbin。
fn find_bin(name: &str) -> Option<String> {
    for p in [
        name,
        &format!("/usr/bin/{name}"),
        &format!("/usr/sbin/{name}"),
        &format!("/sbin/{name}"),
    ] {
        if std::path::Path::new(p).is_file() {
            return Some(p.to_string());
        }
    }
    None
}

fn require_bin(name: &str) -> Result<String> {
    find_bin(name).ok_or_else(|| anyhow::anyhow!("未找到外部命令 {name}"))
}

fn authorize(sender: &str) -> Result<()> {
    let out = Command::new(require_bin("pkcheck")?)
        .args(["--action-id", POLKIT_ACTION, "-u", "--system-bus-name", sender])
        .stdin(std::process::Stdio::null())
        .output()
        .context("执行 pkcheck 失败")?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    match out.status.code() {
        Some(2) => anyhow::bail!("用户取消授权"),
        Some(3) => anyhow::bail!("未通过管理员授权（需要输入管理员密码）"),
        _ => anyhow::bail!("polkit 授权检查失败: {err}"),
    }
}

async fn on_system_bus() -> Result<zbus::Connection> {
    zbus::Connection::system()
        .await
        .context("连接系统 D-Bus 失败（bluetoothd 在跑吗？）")
}

/// 动态发现蓝牙适配器路径（扫 /sys/class/bluetooth/hciX，优先 hci0）。
/// helper 不依赖 io crate，这里内联一份精简实现。
fn adapter_path() -> Option<String> {
    let mut names: Vec<String> = std::fs::read_dir("/sys/class/bluetooth")
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with("hci") && n[3..].chars().all(|c| c.is_ascii_digit()))
        .collect();
    if names.is_empty() {
        return None;
    }
    let chosen = if names.iter().any(|n| n == "hci0") {
        "hci0".to_string()
    } else {
        names.sort();
        names.remove(0)
    };
    Some(format!("/org/bluez/{chosen}"))
}

/// 分步复位：只注销本应用对象 → 检查实例 → 必要时 try-restart。
async fn reset_inner() -> Result<String> {
    let mut steps: Vec<String> = Vec::new();
    let conn = match on_system_bus().await {
        Ok(c) => c,
        Err(e) => {
            warn!("[BT-HELPER] 无法连系统总线，直接 try-restart: {e:#}");
            try_restart_bluetooth()?;
            return Ok("bluetoothd 未响应，已 try-restart".into());
        }
    };

    let adapter = adapter_path().unwrap_or_else(|| "".into());

    // 1. 只注销 MTA 自己的 GATT application。
    let gatt = zbus::Proxy::new(&conn, BLUEZ, adapter.as_str(), GATT_MANAGER_IFACE).await;
    if let Ok(proxy) = gatt {
        let r: Result<(), zbus::Error> = proxy
            .call("UnregisterApplication", &(zbus::zvariant::ObjectPath::try_from(APP_PATH)?,))
            .await;
        match r {
            Ok(()) => {
                info!("[BT-HELPER] 已注销 MTA GATT application");
                steps.push("已注销 MTA GATT 服务".into());
            }
            Err(e) => info!("[BT-HELPER] 无 MTA GATT 残留（{}）", e),
        }
    }

    // 2. 只注销 MTA 自己的 advertisement。
    let adv = zbus::Proxy::new(&conn, BLUEZ, adapter.as_str(), ADV_MANAGER_IFACE).await;
    if let Ok(proxy) = adv {
        let r: Result<(), zbus::Error> = proxy
            .call("UnregisterAdvertisement", &(zbus::zvariant::ObjectPath::try_from(ADV_PATH)?,))
            .await;
        match r {
            Ok(()) => {
                info!("[BT-HELPER] 已注销 MTA advertisement");
                steps.push("已注销 MTA 广播".into());
            }
            Err(e) => info!("[BT-HELPER] 无 MTA 广播残留（{}）", e),
        }
    }

    // 3. 看广播实例是否已清空；清空则不必重启守护进程。
    // 注意：#[interface] 的异步方法跑在 zbus 自己的 executor 线程上，没有 Tokio
    // reactor，不能用 tokio::time::sleep（会 panic "there is no reactor running"）。
    std::thread::sleep(Duration::from_millis(250));
    let instances = advertising_instances(&conn).await;
    if instances == Some(0) {
        steps.push("MTA 残留已清理，未重启 bluetoothd".into());
        return Ok(steps.join("；"));
    }
    if instances.is_none() {
        warn!("[BT-HELPER] 读不到 ActiveInstances（BlueZ 无响应），改走 try-restart");
    } else {
        warn!("[BT-HELPER] 仍有 {} 个广播实例占用（可能属于其他应用），改走 try-restart", instances.unwrap());
    }

    // 4. BlueZ 无响应/残留仍占用：最后手段，try-restart（不启动未运行的服务）。
    warn!("[BT-HELPER] 执行最后手段 try-restart bluetoothd");
    try_restart_bluetooth()?;
    steps.push("已重启 bluetoothd（其他蓝牙设备可能短暂断开）".into());
    Ok(steps.join("；"))
}

/// 读取当前广播实例数（读不到返回 None，视为 BlueZ 无响应）。
async fn advertising_instances(conn: &zbus::Connection) -> Option<u8> {
    let adapter = adapter_path()?;
    let proxy = zbus::Proxy::new(conn, BLUEZ, adapter, ADV_MANAGER_IFACE)
        .await
        .ok()?;
    proxy.get_property::<u8>("ActiveInstances").await.ok()
}

fn try_restart_bluetooth() -> Result<()> {
    let out = Command::new(require_bin("systemctl")?)
        .args(["try-restart", "bluetooth"])
        .stdin(std::process::Stdio::null())
        .output()
        .context("执行 systemctl try-restart bluetooth 失败")?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    anyhow::bail!("systemctl try-restart bluetooth 失败: {err}")
}

fn is_root() -> bool {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|t| {
            t.lines()
                .find_map(|l| l.strip_prefix("Uid:"))
                .and_then(|v| v.split_whitespace().nth(1))
                .and_then(|v| v.parse::<u32>().ok())
        })
        == Some(0)
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    if !is_root() {
        anyhow::bail!("mta-rs-bt-helper 必须以 root 运行");
    }

    let conn = zbus::Connection::system()
        .await
        .context("连接系统 D-Bus 失败")?;
    conn.object_server().at(DBUS_PATH, BtHelper).await?;
    conn.request_name(DBUS_NAME).await?;
    info!("[BT-HELPER] {DBUS_NAME} 就绪");

    tokio::signal::ctrl_c().await?;
    Ok(())
}
