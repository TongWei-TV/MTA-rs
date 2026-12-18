//! 接收服务装配层：BLE 广播 + GATT + P2P 传输管线。
//!
//! UI 通过 [`Event`] 收到请求/进度/结果，通过 [`Command`] 回传用户决定。
//! CLI（`receive` bin）和 GTK 前端共用这一层。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use async_channel::{Receiver, Sender};
use futures_util::StreamExt;
use tokio::sync::oneshot;
use tracing::{info, warn};
use zbus::fdo::{PropertiesChangedArgs, PropertiesProxy};

use mta_linux_io::events::{AskFn, SessionCtl, SessionEvent};
use mta_linux_io::{
    cleanup_stale, ensure_connectable, register_advertisement, register_gatt, AdvProfile,
};

/// 用户在通知里不理会时，超过这个时间按拒绝处理。
pub const ASK_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone)]
pub struct Config {
    pub download_dir: PathBuf,
    pub auto_accept: bool,
    /// 手机看到的设备名；空则用系统设备名。
    pub device_name: String,
    /// 是否开启加密接收：CHAR_STATUS 输出 P-256 公钥，收到加密 P2pInfo 时解密。
    pub encrypt_receive: bool,
}

#[derive(Debug, Clone)]
pub enum Event {
    Started {
        adapter: String,
        address: String,
        device_name: String,
    },
    /// 心跳：广播实例数（None = 读不到）。
    Ble { instances: Option<u16> },
    /// 蓝牙没开/被 rfkill 软阻塞，服务在等待（启动阶段）。
    WaitingBluetooth { blocked: bool },
    /// 适配器电源状态变化（由 PropertiesChanged 订阅触发，不是轮询）。
    ///
    /// `blocked` 仅在 `on == false` 时有意义。收到 `on == false` 后 UI 要忽略
    /// 心跳的 [`Event::Ble`]：关蓝牙时 `ActiveInstances` 仍是 1，心跳每 30 s
    /// 都会报「正常」，否则会把红色状态刷回绿色。
    Power { on: bool, blocked: bool },
    /// 广播注册失败，服务仍存活并会重试；UI 应提示用户手动开关蓝牙。
    AdvRetrying { message: String },
    /// 设备名已更新（设置里改名后立即重注册广播）。
    DeviceName { name: String },
    /// 一次传输会话里的事件。
    Session(SessionEvent),
    Error { message: String },
    Stopped,
}

/// 系统关机/重启时 systemd 会拒绝再激活 bluetoothd，这类错误不应弹「启动失败」。
fn is_shutdown_error(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.contains("shuttingdown")
        || m.contains("shutting down")
        || m.contains("system is shutting down")
}


#[derive(Debug, Clone)]
pub enum Command {
    Decide { task_id: String, accept: bool },
    /// 用户在传输进度通知里点"取消传输"：停止当前接收并发 `user interrupt`。
    CancelTransfer { task_id: String },
    SetAutoAccept(bool),
    SetDownloadDir(PathBuf),
    SetDeviceName(String),
    Shutdown,
}

/// 进程内启动服务（独立线程 + tokio runtime）。返回线程句柄。
pub fn spawn(
    config: Config,
    events: Sender<Event>,
    commands: Receiver<Command>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("mta-linux-receive".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = events.send_blocking(Event::Error {
                        message: format!("创建 tokio runtime 失败: {e}"),
                    });
                    return;
                }
            };
            if let Err(e) = rt.block_on(run(config, events.clone(), commands)) {
                let msg = format!("{e:#}");
                warn!("接收服务退出: {msg}");
                // 系统关机时 bluetoothd 已停，错误是必然的，不弹通知。
                if !is_shutdown_error(&msg) {
                    let _ = events.send_blocking(Event::Error { message: msg });
                }
            }
            let _ = events.send_blocking(Event::Stopped);
        })
        .expect("创建接收线程失败")
}

/// 服务主循环（async，便于 CLI 直接驱动或测试）。
pub async fn run(
    config: Config,
    events: Sender<Event>,
    commands: Receiver<Command>,
) -> Result<()> {
    let session = bluer::Session::new()
        .await
        .context("无法连接 BlueZ（bluetoothd 在跑吗？）")?;
    let adapter = session
        .default_adapter()
        .await
        .context("找不到默认蓝牙适配器")?;
    let address = adapter.address().await?.to_string();
    // 设备 ID 是进程内静态 UUID（不持久化，重启换新），主广播 6B、
    // 名字帧 [0:10]、P2pInfo.id、分组 id 全部同源。
    // register_advertisement 的 local_addr 参数现仅用于 API 兼容，不再派生 ID。
    info!("[SVC] 本机设备 ID={}", mta_linux_io::device_id::local_device_id());

    // GATT 和广播必须共用同一个 D-Bus 连接
    let conn = zbus::Connection::system().await?;

    // 系统关机/重启时 logind 会发 PrepareForShutdown；提前退出，
    // 避免 bluetoothd 已停后还去注册广播，产生「启动失败」通知。
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    tokio::spawn(watch_logind_shutdown(conn.clone(), shutdown_tx));

    wait_bluetooth(&conn, &events).await?;

    if let Some(n) = advertising_instances(&conn).await {
        if n > 0 {
            warn!("[BLE] 启动前检测到 {n} 个广播实例，尝试清理本应用的残留…");
            // 只注销我们自己的对象路径（上一实例注册的同一路径），不碰别的应用。
            cleanup_stale(&conn).await;
            if let Some(after) = advertising_instances(&conn).await {
                if after > 0 {
                    warn!(
                        "[BLE] 清理后仍有 {after} 个广播实例（属于其他应用或未清理成功）；\
                         若注册失败，请在系统设置里关闭再打开蓝牙"
                    );
                } else {
                    info!("[BLE] 残留广播已清理，ActiveInstances = 0");
                }
            }
        }
    }

    let mut device_name = mta_linux_io::truncate_device_name(
        &if config.device_name.trim().is_empty() {
            mta_linux_io::system_device_name()
        } else {
            config.device_name.trim().to_string()
        },
    );
    let (profile, _) = AdvProfile::from_env_or_default();
    info!("[SVC] 广播构造：{}", profile.name());

    info!("[SVC] 注册 GATT…");
    let (gatt, mut p2p_rx) = register_gatt(&conn, &address, config.encrypt_receive).await?;
    info!("[SVC] 注册广播…");
    // 广播注册失败常见于控制器广播状态卡死。不自动重启适配器
    // （会断开用户的耳机/键鼠），而是提示用户手动关开蓝牙，同时后台重试。
    let mut adv = loop {
        // 用户手动关开蓝牙后，Discoverable/Pairable 可能被重置；重试前补一次。
        if let Err(e) = ensure_connectable(&conn).await {
            warn!("[SVC] 重试前设置 Discoverable 失败: {e:#}");
        }
        match register_advertisement(&conn, &address, profile, &device_name).await {
            Ok(a) => break a,
            Err(e) => {
                let msg = format!("{e:#}");
                warn!("[SVC] 广播注册失败，等待用户手动开关蓝牙后重试: {msg}");
                if is_shutdown_error(&msg) {
                    return Ok(());
                }
                let _ = events.send(Event::AdvRetrying { message: msg }).await;
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                    _ = shutdown_rx.recv() => {
                        info!("[SVC] 系统关机，停止广播注册重试");
                        return Ok(());
                    }
                    cmd = commands.recv() => {
                        match cmd {
                            Ok(Command::Shutdown) | Err(_) => return Ok(()),
                            Ok(Command::SetDeviceName(raw)) => {
                                device_name = mta_linux_io::truncate_device_name(
                                    &if raw.trim().is_empty() {
                                        mta_linux_io::system_device_name()
                                    } else {
                                        raw.trim().to_string()
                                    },
                                );
                            }
                            Ok(_) => {}
                        }
                    }
                }
            }
        }
    };

    // 订阅 BlueZ 的 PropertiesChanged：适配器电源/广播实例一变就通知 UI，
    // 不必等 30 s 心跳（心跳保留不动，作为兜底）。
    // 上电时 watcher 还通过 power_tx 通知主循环校验并重注册广播（adv 由主循环持有）。
    let (power_tx, mut power_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    let watcher = tokio::spawn(watch_bluez(
        conn.clone(),
        events.clone(),
        power_tx,
    ));

    let _ = events
        .send(Event::Started {
            adapter: adapter.name().to_string(),
            address,
            device_name: device_name.clone(),
        })
        .await;

    let hub = Arc::new(DecisionHub::default());
    let ask = make_ask(hub.clone());
    let auto_accept = Arc::new(AtomicBool::new(config.auto_accept));
    let out_dir = Arc::new(Mutex::new(config.download_dir.clone()));
    // 进度通知"取消传输"按钮 → Command::CancelTransfer → 置位 → wss 下载循环读取
    let cancel_flag = Arc::new(AtomicBool::new(false));

    // 会话事件 → UI 事件
    let (session_tx, session_rx) = async_channel::unbounded::<SessionEvent>();
    {
        let events = events.clone();
        tokio::spawn(async move {
            while let Ok(se) = session_rx.recv().await {
                if events.send(Event::Session(se)).await.is_err() {
                    break;
                }
            }
        });
    }

    let mut tick = tokio::time::interval(Duration::from_secs(30));
    tick.tick().await;

    let result = loop {
        tokio::select! {
            _ = shutdown_rx.recv() => {
                info!("[SVC] 系统关机，停止接收服务");
                break Ok(());
            }
            _ = tick.tick() => {
                let n = advertising_instances(&conn).await;
                let _ = events.send(Event::Ble { instances: n }).await;
            }
            // 适配器上电：校验广播实例确实属于本连接，必要时注销旧实例并重注册。
            Some(()) = power_rx.recv() => {
                info!("[SVC] 适配器上电，校验并刷新广播实例…");
                if let Err(e) = adv.reregister().await {
                    let msg = format!("{e:#}");
                    if is_shutdown_error(&msg) {
                        info!("[SVC] 关机中，忽略广播重注册失败: {msg}");
                    } else {
                        warn!("[SVC] 广播重注册失败（手机可能搜不到）: {msg}");
                        // 服务仍在运行，不能报「接收服务未运行」；
                        // 提示用户手动关开蓝牙，等下一次上电边沿自动重注册。
                        let _ = events.send(Event::AdvRetrying { message: msg }).await;
                    }
                }
            }
            cmd = commands.recv() => {
                match cmd {
                    Ok(Command::Shutdown) | Err(_) => break Ok(()),
                    Ok(Command::Decide { task_id, accept }) => hub.decide(&task_id, accept),
                    Ok(Command::CancelTransfer { task_id }) => {
                        info!("[SVC] 用户取消接收 {task_id}");
                        cancel_flag.store(true, Ordering::SeqCst);
                    }
                    Ok(Command::SetAutoAccept(v)) => auto_accept.store(v, Ordering::SeqCst),
                    Ok(Command::SetDownloadDir(p)) => {
                        *out_dir.lock().expect("out_dir") = p;
                    }
                    Ok(Command::SetDeviceName(raw)) => {
                        let name = mta_linux_io::truncate_device_name(&if raw.trim().is_empty() {
                            mta_linux_io::system_device_name()
                        } else {
                            raw.trim().to_string()
                        });
                        match adv.set_device_name(&name).await {
                            Ok(()) => {
                                info!("[SVC] 设备名已更新为 {name}，广播已重注册");
                                let _ = events.send(Event::DeviceName { name }).await;
                            }
                            Err(e) => {
                                let msg = format!("更新设备名失败: {e:#}");
                                warn!("[SVC] {msg}");
                                let _ = events.send(Event::AdvRetrying { message: msg }).await;
                            }
                        }
                    }
                }
            }
            msg = p2p_rx.recv() => {
                match msg {
                    Some(bytes) => {
                        info!("\n>>> 收到 P2pInfo: {}", String::from_utf8_lossy(&bytes));
                        let dir = out_dir.lock().expect("out_dir").clone();
                        cancel_flag.store(false, Ordering::SeqCst);
                        let ctl = SessionCtl::with_cancel(
                            Some(session_tx.clone()),
                            if auto_accept.load(Ordering::SeqCst) {
                                None
                            } else {
                                Some(ask.clone())
                            },
                            cancel_flag.clone(),
                        );
                        tokio::spawn(async move {
                            mta_linux_io::wss::handle_p2p_with(&bytes, &dir, &ctl).await;
                        });
                    }
                    None => break Ok(()),
                }
            }
        }
    };

    watcher.abort();

    info!("撤销广播与 GATT…");
    adv.unregister().await.ok();
    gatt.unregister().await.ok();
    tokio::time::sleep(Duration::from_millis(300)).await;
    result
}

/// 等蓝牙可用；GNOME 快捷设置关闭蓝牙会留下 rfkill soft block，
/// 这时 `Set Powered=true` 必失败，只能等用户把开关打开。
async fn wait_bluetooth(conn: &zbus::Connection, events: &Sender<Event>) -> Result<()> {
    let mut failed_without_block = 0u32;
    let mut last_sent: Option<bool> = None;
    loop {
        let state = adapter_power_state(conn).await;
        if state.as_deref() == Some("off-blocked") {
            if last_sent != Some(true) {
                let _ = events
                    .send(Event::WaitingBluetooth { blocked: true })
                    .await;
                last_sent = Some(true);
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
            continue;
        }

        // 刚 unblock 时会经历 off-enabling，等真正 on 再注册 GATT/广播。
        if state.as_deref() == Some("off-enabling") {
            tokio::time::sleep(Duration::from_millis(800)).await;
            continue;
        }

        match ensure_connectable(conn).await {
            Ok(()) if state.as_deref() == Some("on") || state.is_none() => {
                info!("[SVC] 蓝牙已就绪（PowerState={state:?}）");
                return Ok(());
            }
            Ok(()) => {
                tokio::time::sleep(Duration::from_millis(800)).await;
            }
            Err(e) => {
                if state.as_deref() == Some("on") {
                    failed_without_block += 1;
                    if failed_without_block >= 5 {
                        return Err(e.context("蓝牙已上电但 Discoverable/Powered 设置失败"));
                    }
                }
                if last_sent != Some(false) {
                    let _ = events
                        .send(Event::WaitingBluetooth { blocked: false })
                        .await;
                    last_sent = Some(false);
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        }
    }
}

async fn adapter_power_state(conn: &zbus::Connection) -> Option<String> {
    let proxy = zbus::Proxy::new(conn, "org.bluez", "/org/bluez/hci0", "org.bluez.Adapter1")
        .await
        .ok()?;
    proxy.get_property::<String>("PowerState").await.ok()
}

/// 读 LEAdvertisingManager1.ActiveInstances。
async fn advertising_instances(conn: &zbus::Connection) -> Option<u16> {
    let proxy = zbus::Proxy::new(
        conn,
        "org.bluez",
        "/org/bluez/hci0",
        "org.bluez.LEAdvertisingManager1",
    )
    .await
    .ok()?;
    proxy
        .get_property::<u8>("ActiveInstances")
        .await
        .ok()
        .map(u16::from)
}

/// 订阅 `/org/bluez/hci0` 上 `org.freedesktop.DBus.Properties.PropertiesChanged`。
///
/// 只关心两类属性：
/// - `org.bluez.Adapter1` 的 `Powered` / `PowerState`（蓝牙总开关）
/// - `org.bluez.LEAdvertisingManager1` 的 `ActiveInstances`（广播实例数）
///
/// 信号里的 `changed_properties` 只带发生变化的属性，所以收到后一律重新读一次
/// 当前值，再翻译成 [`Event`]。失败不影响主流程，30 s 心跳仍会兜底。
/// 监听 logind 的 `PrepareForShutdown(true)`：系统关机/重启时，
/// Bluetooth 服务会比本应用先停，继续注册广播只会得到
/// `org.freedesktop.systemd1.ShuttingDown`，必须提前安静退出。
async fn watch_logind_shutdown(
    conn: zbus::Connection,
    tx: tokio::sync::mpsc::UnboundedSender<()>,
) {
    let proxy = match zbus::Proxy::new(
        &conn,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .await
    {
        Ok(p) => p,
        Err(e) => {
            warn!("[SVC] 订阅 logind 关机信号失败（不影响接收）: {e}");
            return;
        }
    };
    let mut stream = match proxy.receive_signal("PrepareForShutdown").await {
        Ok(s) => s,
        Err(e) => {
            warn!("[SVC] 订阅 PrepareForShutdown 失败（不影响接收）: {e}");
            return;
        }
    };
    while let Some(msg) = stream.next().await {
        let shutting_down = msg
            .body()
            .deserialize::<bool>()
            .unwrap_or(false);
        if shutting_down {
            info!("[SVC] logind PrepareForShutdown=true");
            let _ = tx.send(());
            break;
        }
    }
}

async fn watch_bluez(
    conn: zbus::Connection,
    events: Sender<Event>,
    power_tx: tokio::sync::mpsc::UnboundedSender<()>,
) {
    let mut stream = match properties_changed_stream(&conn).await {
        Ok(s) => s,
        Err(e) => {
            warn!("[SIG] 订阅 PropertiesChanged 失败（心跳照常兜底）: {e}");
            return;
        }
    };
    info!("[SIG] 已订阅 BlueZ PropertiesChanged（电源 / 广播实例）");

    // 记录上电状态，只在「关 → 开」的边沿触发广播重注册。
    let mut was_on = matches!(adapter_power_state(&conn).await.as_deref(), Some("on"));

    while let Some(sig) = stream.next().await {
        let args = match sig.args() {
            Ok(a) => a,
            Err(e) => {
                warn!("[SIG] 解析 PropertiesChanged 失败: {e}");
                continue;
            }
        };

        let relevant = match args.interface_name().as_str() {
            "org.bluez.Adapter1" => property_touched(&args, &["Powered", "PowerState"]),
            "org.bluez.LEAdvertisingManager1" => {
                property_touched(&args, &["ActiveInstances"])
            }
            _ => false,
        };
        if relevant {
            let is_on = emit_current_state(&conn, &events).await;
            // 关 → 开：通知主循环校验并重注册广播。
            if is_on && !was_on {
                info!("[SIG] 适配器上电边沿 → 触发广播重注册");
                let _ = power_tx.send(());
            }
            was_on = is_on;
        }
    }

    info!("[SIG] PropertiesChanged 订阅结束");
}

async fn properties_changed_stream(
    conn: &zbus::Connection,
) -> Result<zbus::fdo::PropertiesChangedStream> {
    let proxy = PropertiesProxy::builder(conn)
        .destination("org.bluez")?
        .path("/org/bluez/hci0")?
        .build()
        .await?;
    Ok(proxy.receive_properties_changed().await?)
}

/// 属性是否出现在 `changed_properties` 或 `invalidated_properties` 里。
fn property_touched(args: &PropertiesChangedArgs, keys: &[&str]) -> bool {
    keys.iter().any(|k| {
        args.changed_properties().contains_key(*k)
            || args.invalidated_properties().iter().any(|i| i == k)
    })
}

/// 按当前「电源 + 广播实例」补发一次事件。
///
/// 电源不是 `on` 时优先报「蓝牙不可用」：关蓝牙时 BlueZ 并不会注销广播客户端，
/// `ActiveInstances` 仍然是 1，只看实例数会误判成正常。
/// 返回当前是否「已上电」（`PowerState == "on"`），供调用方检测上电边沿。
async fn emit_current_state(conn: &zbus::Connection, events: &Sender<Event>) -> bool {
    let state = adapter_power_state(conn).await;
    // 只有明确读到 "on" 才算上电。关机时 bluetoothd 先停，PowerState
    // 读不到（None）；若把 None 当成上电，会产生「关→开」假边沿，
    // 触发一次注定失败的广播重注册。
    let on = state.as_deref() == Some("on");
    match state.as_deref() {
        Some(s) if s != "on" => {
            let blocked = s == "off-blocked";
            info!("[SIG] 适配器 PowerState={state:?} → 通知 UI（blocked={blocked}）");
            let _ = events
                .send(Event::Power {
                    on: false,
                    blocked,
                })
                .await;
        }
        Some(_) => {
            let instances = advertising_instances(conn).await;
            info!("[SIG] 适配器已上电，广播实例数={instances:?} → 通知 UI");
            let _ = events
                .send(Event::Power {
                    on: true,
                    blocked: false,
                })
                .await;
            let _ = events.send(Event::Ble { instances }).await;
        }
        None => {
            info!("[SIG] 读不到 PowerState（BlueZ 可能正在退出），忽略本次变化");
        }
    }
    on
}

#[derive(Default)]
struct DecisionHub {
    waiters: Mutex<HashMap<String, oneshot::Sender<bool>>>,
}

impl DecisionHub {
    fn decide(&self, task_id: &str, accept: bool) {
        let tx = self
            .waiters
            .lock()
            .expect("decision hub")
            .remove(task_id);
        if let Some(tx) = tx {
            let _ = tx.send(accept);
        }
    }

    async fn ask(self: Arc<Self>, task_id: String) -> bool {
        let (tx, rx) = oneshot::channel();
        self.waiters
            .lock()
            .expect("decision hub")
            .insert(task_id.clone(), tx);
        match tokio::time::timeout(ASK_TIMEOUT, rx).await {
            Ok(Ok(accept)) => accept,
            _ => {
                self.waiters.lock().expect("decision hub").remove(&task_id);
                warn!("[REQ] 等待用户决定超时，按拒绝处理");
                false
            }
        }
    }
}

fn make_ask(hub: Arc<DecisionHub>) -> AskFn {
    Arc::new(move |task_id| {
        let hub = hub.clone();
        Box::pin(async move { hub.ask(task_id).await })
    })
}
