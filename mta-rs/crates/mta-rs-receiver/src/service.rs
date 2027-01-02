//! 接收服务装配层：BLE 广播 + GATT + P2P 传输管线。
//!
//! UI 通过 [`Event`] 收到请求/进度/结果，通过 [`Command`] 回传用户决定。
//! CLI（`receive` bin）和 GTK 前端共用这一层。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use async_channel::{Receiver, Sender};
use futures_util::StreamExt;
use tokio::sync::oneshot;
use tokio::task::{JoinHandle, JoinSet};
use tracing::{info, warn};
use zbus::fdo::{PropertiesChangedArgs, PropertiesProxy};
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use mta_rs_io::advertising::AdvertisementGuard;
use mta_rs_io::events::{AskFn, SessionCtl, SessionEvent};
use mta_rs_io::gatt::{GattGuard, PeerMac};
use mta_rs_io::{
    cleanup_stale, ensure_connectable, register_advertisement, register_gatt, AdvProfile,
};

/// 用户在通知里不理会时，超过这个时间按拒绝处理。
pub const ASK_TIMEOUT: Duration = Duration::from_secs(30);

// 优雅关闭不设后端默认超时：等待上限由发送 [`Command::Shutdown`] 的前端传入，
// `None` 表示一直等会话按协议收尾。前端负责提供它自己的配置/兜底。
// CLI Ctrl-C 发送 [`Command::ForceShutdown`]，走立即断开发送端 BLE 的清理路径；
// 优雅关闭只留给 GUI（也可以由 GUI 显式选择立即清理）。

#[derive(Debug, Clone)]
pub struct Config {
    pub download_dir: PathBuf,
    pub auto_accept: bool,
    /// 发送端看到的设备名；空则用系统设备名。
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
    /// 请求优雅关闭：后端负责取消进行中的会话、等待协议状态帧发出并注销资源。
    /// `timeout` 是前端指定的最长等待时间；`None` 表示后端不设超时，一直等待。
    /// CLI/GUI 只需发送本命令并等待 [`Event::Stopped`]，不要自行断 P2P 或拼 status 帧。
    Shutdown { timeout: Option<Duration> },
    /// 立即关闭（CLI Ctrl-C 测试路径）：不发 WSS 状态帧、不做优雅等待，
    /// 直接断开已识别的发送端 BLE 连接并清理 P2P/广播/GATT。
    ForceShutdown,
}

/// 进程内启动服务（独立线程 + tokio runtime）。返回线程句柄。
pub fn spawn(
    config: Config,
    events: Sender<Event>,
    commands: Receiver<Command>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("mta-rs-receive".into())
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
            info!("[SVC] 服务已停止，发出 Event::Stopped");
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
    info!("[SVC] 本机设备 ID={}", mta_rs_io::device_id::local_device_id());

    // GATT 和广播必须共用同一个 D-Bus 连接
    let conn = zbus::Connection::system().await?;

    // 系统关机/重启时 logind 会发 PrepareForShutdown；提前退出，
    // 避免 bluetoothd 已停后还去注册广播，产生「启动失败」通知。
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    tokio::spawn(watch_logind_shutdown(conn.clone(), shutdown_tx));

    wait_bluetooth(&conn, &events).await?;
    inspect_startup_residuals(&conn).await;

    let mut device_name = mta_rs_io::truncate_device_name(
        &if config.device_name.trim().is_empty() {
            mta_rs_io::system_device_name()
        } else {
            config.device_name.trim().to_string()
        },
    );
    let (profile, _) = AdvProfile::from_env_or_default();
    info!("[SVC] 广播构造：{}", profile.name());

    info!("[SVC] 注册 GATT…");
    // 重启接收服务时，旧实例的 GATT application 可能还没完成注销；
    // BlueZ 会在同一适配器上报 `AlreadyExists` / `No object received`，
    // 短暂退避后重试，避免一次竞态直接让整个接收服务退出。
    let (gatt, mut p2p_rx, peer_mac) = {
        let mut last_err = None;
        let mut registered = None;
        for attempt in 1..=3 {
            match register_gatt(&conn, &address, config.encrypt_receive).await {
                Ok(v) => {
                    registered = Some(v);
                    break;
                }
                Err(e) => {
                    warn!("[SVC] 第 {attempt}/3 次注册 GATT 失败: {e:#}");
                    last_err = Some(e);
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_millis(300 * attempt)) => {}
                        _ = shutdown_rx.recv() => {
                            info!("[SVC] 系统关机，停止 GATT 注册重试");
                            return Ok(());
                        }
                        cmd = commands.recv() => {
                            match cmd {
                                Ok(Command::Shutdown { .. })
                                | Ok(Command::ForceShutdown)
                                | Err(_) => return Ok(()),
                                Ok(_) => {}
                            }
                        }
                    }
                }
            }
        }
        match registered {
            Some(v) => v,
            None => return Err(last_err.unwrap_or_else(|| anyhow::anyhow!("注册 GATT 失败"))),
        }
    };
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
                            Ok(Command::Shutdown { .. })
                            | Ok(Command::ForceShutdown)
                            | Err(_) => return Ok(()),
                            Ok(Command::SetDeviceName(raw)) => {
                                device_name = mta_rs_io::truncate_device_name(
                                    &if raw.trim().is_empty() {
                                        mta_rs_io::system_device_name()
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
    let wss_active = Arc::new(AtomicUsize::new(0));
    let mut p2p_tasks = JoinSet::new();
    let mut shutdown_timeout: Option<Duration> = None;
    let mut force_shutdown = false;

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
            Some(_) = p2p_tasks.join_next() => {}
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
                        warn!("[SVC] 广播重注册失败（发送端可能搜不到）: {msg}");
                        // 服务仍在运行，不能报「接收服务未运行」；
                        // 提示用户手动关开蓝牙，等下一次上电边沿自动重注册。
                        let _ = events.send(Event::AdvRetrying { message: msg }).await;
                    }
                }
            }
            cmd = commands.recv() => {
                match cmd {
                    Ok(Command::Shutdown { timeout }) => {
                        shutdown_timeout = timeout;
                        break Ok(());
                    }
                    Ok(Command::ForceShutdown) => {
                        info!("[SVC] 收到立即关闭请求：直接断开发送端 BLE 并清理（不走优雅关闭）");
                        force_shutdown = true;
                        break Ok(());
                    }
                    Err(_) => break Ok(()),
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
                        let name = mta_rs_io::truncate_device_name(&if raw.trim().is_empty() {
                            mta_rs_io::system_device_name()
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
                        )
                        .with_wss_counter(wss_active.clone());
                        p2p_tasks.spawn(async move {
                            mta_rs_io::wss::handle_p2p_with(&bytes, &dir, &ctl).await;
                        });
                    }
                    None => break Ok(()),
                }
            }
        }
    };

    let had_p2p = !p2p_tasks.is_empty();
    if force_shutdown {
        receive_shutdown(
            &hub,
            &cancel_flag,
            &wss_active,
            &peer_mac,
            &mut p2p_tasks,
            &watcher,
            &mut adv,
            &gatt,
            had_p2p,
        )
        .await;
    } else {
        if had_p2p {
            match shutdown_timeout {
                Some(timeout) => info!(
                    "[SVC] 收到关闭请求：{} 个会话正在建链/传输，最多等待 {}s 让其按协议收尾…",
                    p2p_tasks.len(),
                    timeout.as_secs()
                ),
                None => info!(
                    "[SVC] 收到关闭请求：{} 个会话正在建链/传输，不设超时，等待其按协议收尾…",
                    p2p_tasks.len()
                ),
            }
        } else {
            info!("[SVC] 收到关闭请求：当前无进行中的传输会话");
        }

        // 优雅关闭属于后端职责：GUI/显式优雅关闭只发送 Command::Shutdown，不自己断 P2P
        // 或拼 type=3。这里先让会话走正常取消路径，等它们把状态帧发出去。
        cancel_flag.store(true, Ordering::SeqCst);
        hub.reject_all();
        if had_p2p {
            if let Some(timeout) = shutdown_timeout {
                let deadline = Instant::now() + timeout;
                while !p2p_tasks.is_empty() {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        break;
                    }
                    match tokio::time::timeout(remaining, p2p_tasks.join_next()).await {
                        Ok(Some(_)) => {}
                        Ok(None) => break,
                        Err(_) => break,
                    }
                }
            } else {
                while p2p_tasks.join_next().await.is_some() {}
            }
            if p2p_tasks.is_empty() {
                info!("[SVC] 所有会话已按协议取消并结束");
            } else {
                warn!(
                    "[SVC] 优雅关闭等待超时，仍有 {} 个会话未结束（可能仍在 P2P 建链或尚未完成 WSS 握手），强制中止",
                    p2p_tasks.len()
                );
            }
        }
        stop_p2p_tasks(&mut p2p_tasks).await;
        cleanup_runtime(&watcher, &mut adv, &gatt, had_p2p).await;
    }
    result
}

#[derive(Debug, Clone)]
struct BleConnectionInfo {
    address: String,
    name: String,
}

/// 启动时检查残留状态：广播槽位、仍占用的 BLE 会话（发送端 `_ble_session`/`ble_dev`）、
/// 以及上次异常退出留下的 `mta-p2p` 连接。
///
/// 清理策略：
/// - 广播只清理本应用自己的对象路径；
/// - P2P 仅在没有 BLE 设备连接时自动断开；有 BLE 连接时可能是另一个进行中的会话，
///   只提示不自动清理；
/// - BLE 连接不自动断开（可能属于耳机/键盘等其他蓝牙设备），只列出并提示手动处理。
async fn inspect_startup_residuals(conn: &zbus::Connection) {
    let power = adapter_power_state(conn).await;
    let adv_instances = advertising_instances(conn).await;
    let ble_connections = bluez_connected_devices(conn).await;
    let p2p_result = mta_rs_io::wifi::p2p_active_device().await;
    if let Err(e) = &p2p_result {
        warn!("[SVC] 查询 mta-p2p 活动状态失败: {e}");
    }
    let p2p_label = match &p2p_result {
        Ok(Some(device)) => device.as_str(),
        Ok(None) => "无",
        Err(_) => "查询失败",
    };

    info!(
        "[SVC] 启动残留检查：PowerState={power:?}，ActiveInstances={adv_instances:?}，P2P={p2p_label}"
    );

    match &ble_connections {
        Some(list) if list.is_empty() => {
            info!("[SVC] BLE 会话/设备：未检测到仍连接的蓝牙设备（无残留 _ble_session / ble_dev）");
        }
        Some(list) => {
            let detail = list
                .iter()
                .map(|d| format!("{}（{}）", d.address, d.name))
                .collect::<Vec<_>>()
                .join("，");
            warn!(
                "[SVC] BLE 会话/设备：检测到 {} 个仍连接的蓝牙设备（可能是上次发送残留的 _ble_session / ble_dev）：{detail}",
                list.len()
            );
            warn!(
                "[SVC] 不会自动断开蓝牙连接（可能是耳机/键盘等其他设备）；若确认是残留，\
                 请执行 bluetoothctl disconnect <MAC> 或关闭再打开蓝牙"
            );
        }
        None => warn!(
            "[SVC] BLE 会话/设备：读取 BlueZ 已连接设备失败，无法确认残留 _ble_session / ble_dev"
        ),
    }

    if let Some(n) = adv_instances {
        if n > 0 {
            warn!("[BLE] 启动前检测到 {n} 个广播实例，尝试清理本应用的残留…");
            // 只注销我们自己的对象路径（上一实例注册的同一路径），不碰别的应用。
            cleanup_stale(conn).await;
            match advertising_instances(conn).await {
                Some(0) => info!("[BLE] 残留广播已清理，ActiveInstances = 0"),
                Some(after) => warn!(
                    "[BLE] 清理后仍有 {after} 个广播实例（属于其他应用或未清理成功）；\
                     若注册失败，请在系统设置里关闭再打开蓝牙"
                ),
                None => warn!("[BLE] 清理后读不到 ActiveInstances，无法确认广播槽位是否释放"),
            }
        }
    }

    if let Ok(Some(device)) = &p2p_result {
        match &ble_connections {
            Some(list) if list.is_empty() => {
                warn!(
                    "[SVC] 检测到残留 P2P 连接 mta-p2p（设备 {device}），且没有 BLE 会话占用，自动清理…"
                );
                mta_rs_io::wifi::disconnect_p2p().await;
            }
            Some(_) => warn!(
                "[SVC] 检测到 P2P 连接 mta-p2p（设备 {device}）且仍有 BLE 连接，可能属于另一个进行中的会话；\
                 不自动清理，需要时请执行 nmcli connection down mta-p2p"
            ),
            None => warn!(
                "[SVC] 检测到 P2P 连接 mta-p2p（设备 {device}），但无法确认 BLE 连接状态；\
                 不自动清理，需要时请执行 nmcli connection down mta-p2p"
            ),
        }
    }
}

async fn stop_p2p_tasks(p2p_tasks: &mut JoinSet<()>) {
    if p2p_tasks.is_empty() {
        return;
    }
    p2p_tasks.abort_all();
    while p2p_tasks.join_next().await.is_some() {}
}

/// 注销广播/GATT、断开 mta-p2p，并给 BlueZ 留一点释放时间。
async fn cleanup_runtime(
    watcher: &JoinHandle<()>,
    adv: &mut AdvertisementGuard,
    gatt: &GattGuard,
    had_p2p: bool,
) {
    watcher.abort();

    info!("撤销广播与 GATT…");
    adv.unregister().await.ok();
    gatt.unregister().await.ok();
    if had_p2p {
        mta_rs_io::wifi::disconnect_p2p().await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
}

/// 立即清理路径（CLI Ctrl-C / GUI 需要时也可发送 `Command::ForceShutdown`）。
/// 已进入 WSS 阶段时先发拒绝信号（type=3）再断开发送端 BLE；否则直接中止会话并清理资源。
async fn receive_shutdown(
    hub: &DecisionHub,
    cancel_flag: &Arc<AtomicBool>,
    wss_active: &Arc<AtomicUsize>,
    peer_mac: &PeerMac,
    p2p_tasks: &mut JoinSet<()>,
    watcher: &JoinHandle<()>,
    adv: &mut AdvertisementGuard,
    gatt: &GattGuard,
    had_p2p: bool,
) {
    let wss_entered = wss_active.load(Ordering::SeqCst) > 0;
    if wss_entered {
        info!("[SVC] 立即关闭：检测到 WSS 阶段，先发送拒绝信号（type=3）…");
        cancel_flag.store(true, Ordering::SeqCst);
        // 让等待接收确认的请求按“用户拒绝”返回，并让下载循环在取消检查点发出
        // user interrupt；留出轮询间隔与发送时间，再中止仍未结束的任务。
        hub.reject_all();
        tokio::time::sleep(Duration::from_millis(1000)).await;
    } else {
        info!(
            "[SVC] 立即关闭：{} 个会话将被中止；先断开发送端 BLE 连接…",
            p2p_tasks.len()
        );
        cancel_flag.store(true, Ordering::SeqCst);
    }
    disconnect_ble_peer(peer_mac).await;
    stop_p2p_tasks(p2p_tasks).await;
    cleanup_runtime(watcher, adv, gatt, had_p2p).await;
}

async fn disconnect_ble_peer(peer_mac: &mta_rs_io::gatt::PeerMac) {
    let mac = peer_mac.lock().ok().and_then(|g| g.clone());
    let Some(mac) = mac else {
        warn!(
            "[SVC] 尚未识别发送端 BLE MAC（未收到 GATT 读/写），跳过 bluetoothctl disconnect"
        );
        return;
    };
    info!("[SVC] 断开发送端 BLE 连接: bluetoothctl disconnect {mac}");
    let output = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::process::Command::new("bluetoothctl")
            .arg("disconnect")
            .arg(&mac)
            .output(),
    )
    .await;
    match output {
        Ok(Ok(out)) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            if out.status.success() {
                info!(
                    "[SVC] bluetoothctl disconnect {mac} 完成 stdout={:?} stderr={:?}",
                    stdout.trim(),
                    stderr.trim()
                );
            } else {
                warn!(
                    "[SVC] bluetoothctl disconnect {mac} 失败 status={:?} stdout={:?} stderr={:?}",
                    out.status,
                    stdout.trim(),
                    stderr.trim()
                );
            }
        }
        Ok(Err(e)) => warn!("[SVC] 执行 bluetoothctl disconnect {mac} 失败: {e}"),
        Err(_) => warn!("[SVC] bluetoothctl disconnect {mac} 超时"),
    }
}

async fn bluez_connected_devices(conn: &zbus::Connection) -> Option<Vec<BleConnectionInfo>> {
    let proxy = match zbus::Proxy::new(
        conn,
        "org.bluez",
        "/",
        "org.freedesktop.DBus.ObjectManager",
    )
    .await
    {
        Ok(p) => p,
        Err(e) => {
            warn!("[SVC] 读取 BlueZ 设备列表失败: {e}");
            return None;
        }
    };
    let objects: HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>> =
        match proxy.call("GetManagedObjects", &()).await {
            Ok(v) => v,
            Err(e) => {
                warn!("[SVC] BlueZ GetManagedObjects 失败: {e}");
                return None;
            }
        };

    let mut out = Vec::new();
    for (_path, interfaces) in objects {
        let Some(dev) = interfaces.get("org.bluez.Device1") else {
            continue;
        };
        let connected = dev
            .get("Connected")
            .and_then(|v| bool::try_from(v.clone()).ok())
            .unwrap_or(false);
        if !connected {
            continue;
        }
        let address = dev
            .get("Address")
            .and_then(|v| String::try_from(v.clone()).ok())
            .unwrap_or_else(|| "(未知地址)".to_string());
        let name = dev
            .get("Alias")
            .or_else(|| dev.get("Name"))
            .and_then(|v| String::try_from(v.clone()).ok())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "(无名称)".to_string());
        out.push(BleConnectionInfo { address, name });
    }
    out.sort_by(|a, b| a.address.cmp(&b.address));
    Some(out)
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

fn adapter_path() -> Option<String> {
    mta_rs_io::bluez::adapter_path().ok()
}

async fn adapter_power_state(conn: &zbus::Connection) -> Option<String> {
    let adapter = adapter_path()?;
    let proxy = zbus::Proxy::new(conn, "org.bluez", adapter, "org.bluez.Adapter1")
        .await
        .ok()?;
    proxy.get_property::<String>("PowerState").await.ok()
}

/// 读 LEAdvertisingManager1.ActiveInstances。
async fn advertising_instances(conn: &zbus::Connection) -> Option<u16> {
    let adapter = adapter_path()?;
    let proxy = zbus::Proxy::new(
        conn,
        "org.bluez",
        adapter,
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

/// 订阅适配器（动态发现，如 `/org/bluez/hci1`）上 `org.freedesktop.DBus.Properties.PropertiesChanged`。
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
    let adapter = adapter_path().ok_or_else(|| anyhow::anyhow!("找不到蓝牙适配器"))?;
    let proxy = PropertiesProxy::builder(conn)
        .destination("org.bluez")?
        .path(adapter)?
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
    shutting_down: AtomicBool,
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

    /// 关闭时把所有等待中的决定按“拒绝”释放，并阻止之后新到的请求再进入等待。
    fn reject_all(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        let pending = {
            let mut waiters = self.waiters.lock().expect("decision hub");
            std::mem::take(&mut *waiters)
        };
        for (_, tx) in pending {
            let _ = tx.send(false);
        }
    }

    async fn ask(self: Arc<Self>, task_id: String) -> bool {
        if self.shutting_down.load(Ordering::SeqCst) {
            return false;
        }
        let (tx, rx) = oneshot::channel();
        self.waiters
            .lock()
            .expect("decision hub")
            .insert(task_id.clone(), tx);
        // 与 reject_all() 赛跑：若插入后恰好进入关闭，直接按拒绝处理。
        if self.shutting_down.load(Ordering::SeqCst) {
            self.waiters.lock().expect("decision hub").remove(&task_id);
            return false;
        }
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
