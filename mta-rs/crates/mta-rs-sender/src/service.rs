//! 发送服务装配层：BLE central → P2P GO → WSS/HTTPS 传输。
//!
//! UI 通过 [`SendJob`] 下发任务，通过 [`Event`] 收进度/结果。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use async_channel::Sender;
use tracing::{info, warn};

use serde_json::json;
use mta_rs_io::ble_client;
use mta_rs_io::p2p_go::{self, SendLinkMode};
use mta_rs_io::sender_transport::{self, SenderConfig, SenderEvent};
use mta_rs_io::scan::FoundDevice;

// [TEMP-DIAG] 临时诊断开关：接收端发起 /websocket（进入 WSS 阶段）时是否立即断开 BLE。
// 为排查魅族 17 在 WSS 握手阶段不响应的问题，临时关闭该自动断开动作；
// 诊断完成后改回 true 即可恢复原行为。
const DISCONNECT_BLE_ON_WSS_CONNECT: bool = false;

/// 一次发送任务。
#[derive(Debug, Clone)]
pub struct SendJob {
    pub device: FoundDevice,
    pub files: Vec<PathBuf>,
    /// 写入 WSS `senderName`：设置里的自定义名，空则由调用方解析为系统设备名。
    pub sender_name: String,
    /// 设置里是否允许不支持 P2P 时用普通 AP 冒充。
    pub ap_p2p_emulation: bool,
    /// 设置里是否允许接收端未接入时自动重发凭据。
    pub auto_resend_credentials: bool,
    /// 用户取消发送（先发 status 再断网）。
    pub cancel: Arc<AtomicBool>,
}

/// 发送任务的后端控制句柄：登记当前 BLE 设备、P2P/AP 分组与 WSS 会话，
/// 分别提供取消动作与资源清理。
#[derive(Clone)]
pub struct SendControl {
    cancel: Arc<AtomicBool>,
    ble: Arc<Mutex<Option<bluer::Device>>>,
    group: Arc<Mutex<Option<(String, bool)>>>,
    ws: Arc<Mutex<Option<sender_transport::WsCleanup>>>,
}

impl SendControl {
    fn new(cancel: Arc<AtomicBool>) -> Self {
        Self {
            cancel,
            ble: Arc::new(Mutex::new(None)),
            group: Arc::new(Mutex::new(None)),
            ws: Arc::new(Mutex::new(None)),
        }
    }

    fn set_ble(&self, dev: &bluer::Device) {
        if let Ok(mut guard) = self.ble.lock() {
            *guard = Some(dev.clone());
        }
    }

    fn set_group(&self, ifname: &str, via_helper: bool) {
        if let Ok(mut guard) = self.group.lock() {
            *guard = Some((ifname.to_string(), via_helper));
        }
    }

    fn set_ws_cleanup(&self, cleanup: sender_transport::WsCleanup) {
        if let Ok(mut guard) = self.ws.lock() {
            *guard = Some(cleanup);
        }
    }

    /// 对当前 `ble_dev` 调用 `disconnect().await`。
    async fn cleanup_ble(&self) {
        let dev = self.ble.lock().ok().and_then(|mut guard| guard.take());
        let Some(dev) = dev else { return };
        match dev.disconnect().await {
            Ok(()) => info!("[SEND] 已断开 BLE 连接"),
            Err(e) => warn!("[SEND] 断开 BLE 连接失败: {e:#}"),
        }
    }

    /// 取消动作：置位取消标志；WSS 已开始时先发 `status type=3 reason="user refuse"`
    /// 并等待写出，不等待文件传输完成，随后立即执行 cleanup 释放分组/BLE。
    pub async fn send_cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        if let Some(ws) = self.ws.lock().ok().and_then(|mut guard| guard.take()) {
            if ws.is_active() {
                ws.send_user_refuse().await;
            }
        }
        self.cleanup().await;
    }

    /// 只释放资源：撤销 P2P/AP 分组并断开 BLE。正常退出、异常退出、取消后均可调用，
    /// 可重复调用。
    pub async fn cleanup(&self) {
        // WS 清理句柄只属于取消动作；资源清理阶段直接丢弃。
        let _ = self.ws.lock().ok().and_then(|mut guard| guard.take());
        let group = self.group.lock().ok().and_then(|mut guard| guard.take());
        if let Some((ifname, via_helper)) = group {
            cleanup_group(&ifname, via_helper).await;
        }
        self.cleanup_ble().await;
    }
}

#[derive(Debug, Clone)]
pub enum Event {
    /// 建网点中。
    Preparing {
        device: String,
        mode: SendLinkMode,
    },
    /// BLE 凭据已写入，等待接收端连接。
    WaitingReceiver {
        port: u16,
        ip: String,
        ssid: String,
        psk: String,
        mode: SendLinkMode,
    },
    /// sendRequest 已发出。
    RequestSent,
    /// 传输进度（按 ZIP 字节）。
    Progress { transferred: u64, total: u64 },
    /// 对端确认完成。
    Completed,
    /// 对端拒绝。
    Rejected { reason: String },
    /// 对端报告文件未收齐（type=2）。
    Incomplete,
    /// 用户主动取消发送。
    Cancelled,
    /// 失败。
    Failed { reason: String },
    /// 任务结束。
    Finished,
}

/// 在 tokio runtime 上跑一次发送任务，结果通过 `events` 上报。
pub async fn run(job: SendJob, events: Sender<Event>) -> Result<()> {
    let control = SendControl::new(job.cancel.clone());
    run_with_control(job, events, control).await
}

async fn run_with_control(job: SendJob, events: Sender<Event>, control: SendControl) -> Result<()> {
    let result = run_inner(job, events, &control).await;
    // 无论正常结束、取消还是任何提前返回，都在离开前清理 BLE 和分组。
    control.cleanup().await;
    result
}

/// 等待取消标志置位；用于在 BLE/GATT 或建网阶段及时中断长等待。
async fn wait_cancel(cancel: &Arc<AtomicBool>) {
    while !cancel.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn run_inner(job: SendJob, events: Sender<Event>, control: &SendControl) -> Result<()> {
    let emit = |e: Event| {
        let _ = events.try_send(e);
    };

    // 面板与发送服务各探测一次：面板用于即时拦截，服务端用于按当前硬件复核，
    // 避免用户在面板打开后换网卡/驱动造成模式不一致。
    let ifname = p2p_go::detect_wireless_ifname().ok_or_else(|| {
        emit(Event::Finished);
        anyhow!("没有找到可用的无线网卡，无法发送文件")
    })?;
    let cap = p2p_go::capability();
    let mut mode = if cap.can_use_p2p() {
        SendLinkMode::P2pGo
    } else if job.ap_p2p_emulation {
        SendLinkMode::ApEmulation
    } else {
        emit(Event::Failed {
            reason: format!(
                "{} 请在「设置 → 发送」中开启「用普通 AP 冒充 Wi-Fi Direct GO」，\
                 或换用支持 P2P 的无线网卡。",
                cap.unsupported_message()
            ),
        });
        emit(Event::Finished);
        return Err(anyhow!("网卡不支持 P2P 且未允许 AP 冒充"));
    };

    emit(Event::Preparing {
        device: job.device.name.clone(),
        mode,
    });

    // 0) 先连 GATT、读 DeviceInfo（先于建组）：建组会切无线芯片，
    //    先建立 BLE 连接可避免 "target object was either not present or removed"。
    let _ble_session = bluer::Session::new().await.context("连接 BlueZ 失败")?;
    let ble_adapter = _ble_session
        .default_adapter()
        .await
        .context("找不到蓝牙适配器")?;
    let ble_addr: bluer::Address = job
        .device
        .address
        .parse()
        .map_err(|_| anyhow!("设备地址非法: {}", job.device.address))?;
    let (mut ble_dev, ble_info) = tokio::select! {
        biased;
        _ = wait_cancel(&job.cancel) => {
            emit(Event::Cancelled);
            emit(Event::Finished);
            return Ok(());
        }
        result = ble_client::read_device_info(&ble_adapter, ble_addr) => {
            result.context("连接接收端蓝牙失败")?
        }
    };
    if job.cancel.load(Ordering::SeqCst) {
        emit(Event::Cancelled);
        emit(Event::Finished);
        return Ok(());
    }
    control.set_ble(&ble_dev);
    tracing::info!("[CAP][SEND-DEVINFO] 收到 DeviceInfo = {ble_info}");
    tracing::info!(
        "[CAP][SEND-DEVINFO] peer_key = {:?}",
        ble_client::peer_key(&ble_info)
            .map(|k| format!("{}...(长度{})", &k[..k.len().min(20)], k.len()))
    );

    // 1) 建网：优先真 P2P GO；失败且用户允许时自动回退普通 AP（本机常见：
    //    wpa_cli/P2P 控制面不可用，或组接口地址/DHCP 需要 root 权限）。
    //    顺序：建网 → 等芯片稳定 → BLE 写凭据（接收端收到凭据后会立即连热点）。
    let mut via_helper = false;
    let group = match mode {
        SendLinkMode::P2pGo => {
            let bands = preferred_bands(job.device.flags);
            info!(
                "[SEND-SVC] 对端 flags={:?}，创建 GO 频段尝试顺序={:?}",
                job.device.flags, bands
            );
            // 优先 root helper：独立 supplicant + persistent 凭据，稳定且不需读密码。
            let helper_result = if mta_rs_io::p2p_helper::available().await {
                // SSID/id/PSK/bssid 复用持久化分组；PSK 与 SSID 同生命周期。
                let stored = p2p_go::prepare_group(&ifname).await;
                let mut result: Option<Result<p2p_go::GroupInfo>> = None;
                for band in bands {
                    match mta_rs_io::p2p_helper::create_group(
                        &ifname,
                        &stored.id,
                        &stored.ssid,
                        &stored.psk,
                        *band,
                    )
                    .await
                    {
                        Ok(g) => {
                            result = Some(Ok(g));
                            break;
                        }
                        Err(e) => {
                            if *band == 5 && bands.len() > 1 {
                                warn!(
                                    "[SEND-SVC] helper 5GHz 建组失败，回退 2.4GHz: {e:#}"
                                );
                            } else {
                                result = Some(Err(e));
                            }
                        }
                    }
                }
                result.unwrap_or_else(|| Err(anyhow!("helper 未尝试任何频段")))
            } else {
                Err(anyhow!("P2P helper 未安装或未启动，使用本地建组"))
            };
            match helper_result {
                Ok(g) => {
                    via_helper = true;
                    info!(
                        "[SEND-SVC] P2P GO 由 root helper 建立: ssid={} bssid={} freq={}MHz",
                        g.ssid, g.mac, g.freq
                    );
                    g
                }
                Err(e) => {
                    warn!("[SEND-SVC] helper 建组失败，回退本地路径: {e:#}");
                    match p2p_go::start_p2p_group(&ifname, bands).await {
                        Ok(g) => g,
                        Err(e) => {
                            p2p_go::stop_group(&ifname).await;
                            if !job.ap_p2p_emulation {
                                return Err(e).context(
                                    "启动 Wi-Fi Direct GO 失败（P2P 控制面或网络权限不可用）。\
                                     如需用普通 AP 发送，请先在「设置 → 发送」中开启\
                                     「用普通 AP 冒充 Wi-Fi Direct GO」",
                                );
                            }
                            warn!("[SEND-SVC] P2P GO 建网失败，按设置回退普通 AP 近似: {e:#}");
                            mode = SendLinkMode::ApEmulation;
                            emit(Event::Preparing {
                                device: job.device.name.clone(),
                                mode,
                            });
                            start_ap_group(&ifname).await.context("启动热点 AP 失败")?
                        }
                    }
                }
            }
        }
        SendLinkMode::ApEmulation => {
            start_ap_group(&ifname).await.context("启动热点 AP 失败")?
        }
    };
    // P2P 组创建会动共享无线芯片，等蓝牙侧稳定后再连 BLE，
    // 否则常见 "target object was either not present or removed"。
    if mode == SendLinkMode::P2pGo {
        tokio::select! {
            biased;
            _ = wait_cancel(&job.cancel) => {
                emit(Event::Cancelled);
                emit(Event::Finished);
                return Ok(());
            }
            _ = tokio::time::sleep(Duration::from_secs(3)) => {}
        }
    }
    let group_ifname = group.ifname.clone();
    control.set_group(&group_ifname, via_helper);
    let group_ip = group.ip.clone();
    let group_ssid = group.ssid.clone();
    let group_psk = group.psk.clone();
    // 设备级id（生成规则：进程内静态 UUID v4；从分组凭据来，对齐真机"删分组/重启都不变"）：
    // 用于 P2pInfo.id / WSS senderId，二者真机抓包都是设备级id、非任务 ID。
    let device_id = group.id.clone();
    // 业务任务 ID（JSON task_id/id、/download?taskId=）：与真机同规则生成
    // —— new Random(currentTimeMillis()).nextLong() 的十进制串（可为负数）。
    let task_id = mta_rs_core::task_id::current_task_id();
    tracing::info!("[SEND] 业务任务 ID = {}（Random(now ms).nextLong()）", task_id);
    // 2) 先把 WSS/HTTPS 服务准备好（打包 ZIP + 监听端口 + TLS），再写凭据。
    //    接收端拿到 P2pInfo 后可能立刻连上来（大文件打包耗时更明显），
    //    服务必须已经在监听，否则接收端会连到一个没人接的端口。
    let port = free_port().await?;
    let cfg = SenderConfig {
        task_id: task_id.clone(),
        sender_id: device_id.clone(),
        files: job.files.clone(),
        sender_name: job.sender_name.clone(),
        bind: group_ip.clone(),
        port,
        cancel: job.cancel.clone(),
    };
    let prepared = match sender_transport::prepare_session(&cfg).await {
        Ok(p) => p,
        Err(e) => {
            control.cleanup().await;
            emit(Event::Finished);
            return Err(e).context("准备 WSS 发送服务失败");
        }
    };
    let port = prepared.port();
    let (tx, rx) = async_channel::unbounded::<SenderEvent>();
    let (ws_connected_tx, mut ws_connected_rx) = tokio::sync::watch::channel(false);
    let events_fwd = events.clone();
    let (fwd_ip, fwd_ssid, fwd_psk) =
        (group_ip.clone(), group_ssid.clone(), group_psk.clone());
    let mut forward = tokio::spawn(async move {
        let emit = |e: Event| {
            let _ = events_fwd.try_send(e);
        };
        while let Ok(e) = rx.recv().await {
            match e {
                SenderEvent::Started { port } => emit(Event::WaitingReceiver {
                    port,
                    ip: fwd_ip.clone(),
                    ssid: fwd_ssid.clone(),
                    psk: fwd_psk.clone(),
                    mode,
                }),
                SenderEvent::RequestSent => emit(Event::RequestSent),
                SenderEvent::Progress {
                    transferred,
                    total,
                } => emit(Event::Progress {
                    transferred,
                    total,
                }),
                SenderEvent::Completed => emit(Event::Completed),
                SenderEvent::Rejected { reason } => emit(Event::Rejected { reason }),
                SenderEvent::Incomplete => emit(Event::Incomplete),
                SenderEvent::Cancelled => emit(Event::Cancelled),
                SenderEvent::Failed { reason } => emit(Event::Failed { reason }),
            }
        }
    });
    // 服务先跑起来（accept 已在等待），随后才写凭据。
    let (ws_cleanup, ws_cleanup_rx) = sender_transport::cleanup_channel();
    control.set_ws_cleanup(ws_cleanup);
    let mut server = tokio::spawn(sender_transport::run_session_with_cleanup(
        prepared,
        cfg,
        tx,
        Some(ws_connected_tx),
        Some(ws_cleanup_rx),
    ));
    // 3) 写加密后的 P2pInfo（用建组前已建立的 BLE 连接；失效则重连再写）
    let plain = std::env::var("MTA_SEND_PLAIN").as_deref() == Ok("1");
    let peer_key = if plain {
        tracing::warn!("[SEND] MTA_SEND_PLAIN=1，强制明文 P2pInfo（忽略对端 key）");
        None
    } else {
        ble_client::peer_key(&ble_info)
    };
    // 重发策略：默认写 BSSID（魅族17 等按 BSSID 精确连接），失败后改 p2p_dev_addr
    // （红米等 Android P2P fast-connect 认主接口 P2P 地址）。两者都缓存，重写时切换。
    let p2p_dev_addr = if group.p2p_dev_addr.is_empty() {
        &group.mac
    } else {
        &group.p2p_dev_addr
    };
    let info_json_bssid = p2p_info_json(&group, &group.mac, port, &device_id, peer_key)?;
    let info_json_p2p_dev = p2p_info_json(&group, p2p_dev_addr, port, &device_id, peer_key)?;
    // ===== [CAP] 采集点：P2pInfo 加密前后对照 =====
    tracing::info!("[CAP][SEND-P2P-PLAIN] 明文凭据(发送前): id={} ssid={} psk={} mac={} port={} freq={}MHz",
        device_id, group.ssid, group.psk, group.mac, port, group.freq);
    tracing::info!("[CAP][SEND-P2P-FINAL] 初始写入值(BSSID,可能加密) = {info_json_bssid}");
    tracing::info!("[CAP][SEND-P2P-FINAL] 备用写入值(p2p_dev_addr={p2p_dev_addr},可能加密) = {info_json_p2p_dev}");
    let write_result = async {
        if let Err(e) = ble_client::write_p2p_info(&ble_dev, &info_json_bssid).await {
            warn!("[SEND] 建组后原 BLE 连接失效，重连写凭据: {e:#}");
            let (dev2, _info2) = ble_client::read_device_info(&ble_adapter, ble_addr)
                .await
                .context("建组后重连 BLE 失败")?;
            ble_client::write_p2p_info(&dev2, &info_json_bssid).await?;
            ble_dev = dev2;
            control.set_ble(&ble_dev);
        }
        emit(Event::WaitingReceiver {
            port,
            ip: group_ip.clone(),
            ssid: group_ssid.clone(),
            psk: group_psk.clone(),
            mode,
        });
        Ok::<(), anyhow::Error>(())
    }
    .await;

    if let Err(e) = write_result {
        server.abort();
        control.cleanup().await;
        emit(Event::Finished);
        return Err(e);
    }

    // 3.5) 接收端接入兜底：写凭据后每 5 秒检查 GO 接口关联数，直到 WSS 开始。
    //      只关注"设备数由 1→0"这一次掉线：当 checks<12、WSS 未开始、且尚未重发过时，
    //      重写一次 P2pInfo（改用 p2p_dev_addr）后结束检查；其余情况直接结束检查，
    //      后续交给服务端会话结果处理。
    let mut checks: u32 = 0; // 5s 检查次数
    let mut rewrites: u32 = 0; // 已重发凭据次数（上限 1）
    let mut prev_station: usize = 0; // 上一次的 station 数，用于判定 1→0
    let result: Result<()> = if mode == SendLinkMode::P2pGo {
        let mut server_result: Option<Result<()>> = None;
        loop {
            tokio::select! {
                done = &mut server => {
                    server_result = Some(match done {
                        Ok(Ok(())) => Ok(()),
                        Ok(Err(e)) => Err(e),
                        Err(e) => Err(anyhow!("发送服务异常退出: {e}")),
                    });
                    break;
                }
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                peer = ws_connected_rx.changed() => {
                    if peer.is_err() {
                        break;
                    }
                    if *ws_connected_rx.borrow() {
                        if DISCONNECT_BLE_ON_WSS_CONNECT {
                            info!("[SEND] 接收端已发起 /websocket，准备断开 BLE 连接");
                            control.cleanup_ble().await;
                        } else {
                            // [TEMP-DIAG] 保留 BLE 连接，观察魅族 17 的 WSS 握手是否恢复。
                            info!("[SEND][TEMP-DIAG] 接收端已发起 /websocket，按诊断开关保留 BLE 连接（不断开）");
                        }
                        break;
                    }
                }
            }
            checks += 1;
            // 循环守卫：次数>=12 或已重发过一次，直接结束检查。
            if checks >= 12 || rewrites >= 1 {
                info!("[SEND] 检查达到 12 次或已重发过凭据，结束检查（checks={checks}, rewrites={rewrites}）");
                break;
            }
            let station_count = go_station_count().await;
            let dropped = prev_station > 0 && station_count == 0;
            prev_station = station_count;
            if !dropped {
                // 还没出现"由 1 变 0"：继续每 5 秒检查。
                info!("[SEND] 第 {checks}/12 次检查：station={station_count}（尚未出现 1→0）");
                continue;
            }
            // 设备数由 1→0：改用 p2p_dev_addr 重发一次新凭据后结束检查。
            // 注意：这是"更换 mac 后的新凭据发送"，与 auto_resend_credentials
            // 开关（控制 GO 始终无接入时的重复重发）无关，不受其限制。
            rewrites += 1;
            info!(
                "[SEND] 第 {checks}/12 次检查：设备数 1→0，重发新凭据（mac={p2p_dev_addr}，凭据重发计数={rewrites}）"
            );
            // 改用 p2p_dev_addr：BSSID 已证明连不上，Android P2P fast-connect
            // 认的是主接口 P2P 地址（红米等）。
            if let Err(e) = ble_client::write_p2p_info(&ble_dev, &info_json_p2p_dev).await {
                warn!("[SEND] 原 BLE 连接重写失败，重连后再写: {e:#}");
                match ble_client::read_device_info(&ble_adapter, ble_addr).await {
                    Ok((dev2, _)) => {
                        if let Err(e) =
                            ble_client::write_p2p_info(&dev2, &info_json_p2p_dev).await
                        {
                            warn!("[SEND] 凭据重写失败: {e:#}");
                        }
                        ble_dev = dev2;
                        control.set_ble(&ble_dev);
                    }
                    Err(e) => warn!("[SEND] 重连 BLE 失败，跳过本次重写: {e:#}"),
                }
            }
            break;
        }
        match server_result {
            Some(r) => r,
            None => match server.await {
                Ok(Ok(())) => Ok(()),
                Ok(Err(e)) => Err(e),
                Err(e) => Err(anyhow!("发送服务异常退出: {e}")),
            },
        }
    } else {
        // AP 冒充模式无 P2P station 可查：等服务结束，同时等待接收端发起 /websocket。
        let mut server_result: Option<Result<()>> = None;
        loop {
            tokio::select! {
                done = &mut server => {
                    server_result = Some(match done {
                        Ok(Ok(())) => Ok(()),
                        Ok(Err(e)) => Err(e),
                        Err(e) => Err(anyhow!("发送服务异常退出: {e}")),
                    });
                    break;
                }
                peer = ws_connected_rx.changed() => {
                    if peer.is_err() {
                        break;
                    }
                    if *ws_connected_rx.borrow() {
                        if DISCONNECT_BLE_ON_WSS_CONNECT {
                            info!("[SEND] 接收端已发起 /websocket，准备断开 BLE 连接");
                            control.cleanup_ble().await;
                        } else {
                            // [TEMP-DIAG] 保留 BLE 连接，观察魅族 17 的 WSS 握手是否恢复。
                            info!("[SEND][TEMP-DIAG] 接收端已发起 /websocket，按诊断开关保留 BLE 连接（不断开）");
                        }
                        break;
                    }
                }
            }
        }
        match server_result {
            Some(r) => r,
            None => match server.await {
                Ok(Ok(())) => Ok(()),
                Ok(Err(e)) => Err(e),
                Err(e) => Err(anyhow!("发送服务异常退出: {e}")),
            },
        }
    };
    // run_session 用 try_send 投递最终事件后立刻返回；这里等转发任务
    // 把 Completed/Rejected/Failed 真正送到 UI，不能直接 abort。
    let _ = tokio::time::timeout(Duration::from_secs(2), &mut forward).await;
    forward.abort();
    control.cleanup().await;
    emit(Event::Finished);
    result
}

/// GO 侧当前关联设备数（`iw dev <p2p-iface> station dump` 里的 Station 条数）。
async fn go_station_count() -> usize {
    let devs = match tokio::process::Command::new("/usr/sbin/iw")
        .arg("dev")
        .output()
        .await
    {
        Ok(o) => o,
        Err(_) => return 0,
    };
    let text = String::from_utf8_lossy(&devs.stdout).to_string();
    let ifaces: Vec<String> = text
        .lines()
        .filter_map(|l| {
            let rest = l.trim().strip_prefix("Interface ")?;
            rest.starts_with("p2p-").then(|| rest.trim().to_string())
        })
        .collect();
    let mut count = 0usize;
    for ifname in ifaces {
        if let Ok(o) = tokio::process::Command::new("/usr/sbin/iw")
            .args(["dev", &ifname, "station", "dump"])
            .output()
            .await
        {
            count += String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter(|l| l.starts_with("Station "))
                .count();
        }
    }
    count
}

/// 结束会话：helper 建的组交给 helper 拆，本地建的组本地拆。
async fn cleanup_group(ifname: &str, via_helper: bool) {
    if via_helper {
        if let Err(e) = mta_rs_io::p2p_helper::destroy_group().await {
            warn!("[SEND-SVC] helper DestroyGroup 失败: {e:#}");
        }
    } else {
        p2p_go::stop_group(ifname).await;
    }
}

/// 按对端广播 flags 选择建组频段：bit0=支持 5G 时先 5GHz、失败回退 2.4GHz；
/// 未知或不支持 5G 时直接使用 2.4GHz。具体信道由 wpa_supplicant 选。
fn preferred_bands(flags: Option<u8>) -> &'static [u32] {
    if flags.map_or(false, |f| f & 0x01 != 0) {
        &[5, 2]
    } else {
        &[2]
    }
}

/// 启动普通 AP 近似 P2P GO（仅在网卡不支持 P2P，或 P2P 建网失败且用户允许时）。
async fn start_ap_group(ifname: &str) -> Result<p2p_go::GroupInfo> {
    let mut group = p2p_go::prepare_group(ifname).await;
    // 采集模式：不真起热点，让流程走到 BLE 写凭据后超时（与之前采集一致）。
    let capture_mode = std::env::var("MTA_SEND_CAPTURE").as_deref() == Ok("1");
    if !capture_mode {
        p2p_go::activate_group(&mut group).await?;
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    Ok(group)
}

/// 组 IP 上选一个空闲端口（让 OS 分配，返回实际端口）。
async fn free_port() -> Result<u16> {
    let s = tokio::net::TcpListener::bind("0.0.0.0:0")
        .await
        .context("分配端口失败")?;
    Ok(s.local_addr()?.port())
}

fn p2p_info_json(
    group: &p2p_go::GroupInfo,
    mac: &str,
    port: u16,
    send_id: &str,
    peer_key: Option<&str>,
) -> Result<serde_json::Value> {
    let plain = json!({
        "id": send_id,
        "ssid": group.ssid,
        "psk": group.psk,
        "mac": mac,
        "port": port,
        "freq": group.freq,
    });
    mta_rs_io::crypto::encrypt_p2p_info(&plain, peer_key)
}

/// 一次发送任务的线程句柄与控制句柄。
pub struct SendHandle {
    join: std::thread::JoinHandle<()>,
    control: SendControl,
}

impl SendHandle {
    pub fn control(&self) -> SendControl {
        self.control.clone()
    }

    pub fn join(self) -> std::thread::Result<()> {
        self.join.join()
    }
}

/// 在独立线程 + tokio runtime 里启动一次发送任务。
pub fn spawn(job: SendJob, events: Sender<Event>) -> SendHandle {
    let control = SendControl::new(job.cancel.clone());
    let thread_control = control.clone();
    let join = std::thread::Builder::new()
        .name("mta-rs-send".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = events.try_send(Event::Failed {
                        reason: format!("创建 runtime 失败: {e}"),
                    });
                    let _ = events.try_send(Event::Finished);
                    return;
                }
            };
            if let Err(e) = rt.block_on(run_with_control(job, events.clone(), thread_control.clone())) {
                warn!("[SEND-SVC] 发送失败: {e:#}");
                let _ = events.try_send(Event::Failed {
                    reason: format!("{e:#}"),
                });
                let _ = events.try_send(Event::Finished);
            }
        })
        .expect("创建发送线程失败");
    SendHandle { join, control }
}

#[cfg(test)]
mod tests {
    use super::p2p_info_json;
    use super::p2p_go;

    #[test]
    fn p2p_info_without_key_stays_plain() {
        let g = p2p_go::GroupInfo {
            id: "137898b99b2b4ee".into(),
            ssid: "DIRECT-AB".into(),
            psk: "12345678".into(),
            mac: "16:52:34:74:fb:23".into(),
            p2p_dev_addr: "16:52:34:74:fb:23".into(),
            ip: "10.42.0.1".into(),
            ifname: "wlp2s0".into(),
            freq: 2412,
        };
        let v = p2p_info_json(&g, &g.mac, 46321, "137898b99b2b4ee", None).unwrap();
        assert_eq!(v["ssid"], "DIRECT-AB");
        assert_eq!(v["port"], 46321);
        assert_eq!(v["id"], "137898b99b2b4ee");
        assert_eq!(v["freq"], 2412);
        assert!(v.get("key").is_none(), "无 key 时不应输出 key 字段");
    }

}
