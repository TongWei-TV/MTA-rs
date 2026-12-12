//! 发送服务装配层：BLE central → P2P GO → WSS/HTTPS 传输。
//!
//! UI 通过 [`SendJob`] 下发任务，通过 [`Event`] 收进度/结果。

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use async_channel::Sender;
use tracing::warn;

use serde_json::json;
use mtapy_io::ble_client;
use mtapy_io::p2p_go;
use mtapy_io::sender_transport::{self, SenderConfig, SenderEvent};
use mtapy_io::scan::FoundDevice;

/// 一次发送任务。
#[derive(Debug, Clone)]
pub struct SendJob {
    pub device: FoundDevice,
    pub files: Vec<PathBuf>,
    /// 写入 WSS `senderName`：设置里的自定义名，空则由调用方解析为系统设备名。
    pub sender_name: String,
}

#[derive(Debug, Clone)]
pub enum Event {
    /// 建 P2P 组中。
    Preparing { device: String },
    /// BLE 凭据已写入，等待手机连接。
    WaitingReceiver {
        port: u16,
        ip: String,
        ssid: String,
        psk: String,
    },
    /// sendRequest 已发出。
    RequestSent,
    /// 传输进度（按 ZIP 字节）。
    Progress { transferred: u64, total: u64 },
    /// 对端确认完成。
    Completed,
    /// 对端拒绝。
    Rejected { reason: String },
    /// 失败。
    Failed { reason: String },
    /// 任务结束。
    Finished,
}

/// 在 tokio runtime 上跑一次发送任务，结果通过 `events` 上报。
pub async fn run(job: SendJob, events: Sender<Event>) -> Result<()> {
    let emit = |e: Event| {
        let _ = events.try_send(e);
    };

    emit(Event::Preparing {
        device: job.device.name.clone(),
    });

    // 1) 准备热点凭据 → 启动 AP → 等芯片稳定 → BLE 写凭据（顺序见 PROGRESS §18.15）。
    //    本机网卡不支持 P2P，统一走 NetworkManager 热点 P2P GO 模式。
    let ifname = "wlp2s0";
    let mut group = p2p_go::prepare_group(ifname).await;
    // 采集模式：不真起热点，让流程走到 BLE 写凭据后超时（与之前采集一致）。
    let capture_mode = std::env::var("MTA_SEND_CAPTURE").as_deref() == Ok("1");
    if !capture_mode {
        if let Err(e) = p2p_go::activate_group(&mut group).await {
            emit(Event::Failed { reason: format!("{e:#}") });
            emit(Event::Finished);
            return Err(e).context("启动热点 AP 失败");
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    let group_ifname = group.ifname.clone();
    let group_ip = group.ip.clone();
    let group_ssid = group.ssid.clone();
    let group_psk = group.psk.clone();
    // 设备级id（生成规则：进程内静态 UUID v4；从分组凭据来，对齐真机"删分组/重启都不变"）：
    // 用于 P2pInfo.id / WSS senderId，二者真机抓包都是设备级id、非任务 ID。
    let device_id = group.id.clone();
    // 业务任务 ID（JSON task_id/id、/download?taskId=）：与真机同规则生成
    // —— new Random(currentTimeMillis()).nextLong() 的十进制串（可为负数）。
    let task_id = mtapy_core::task_id::current_task_id();
    tracing::info!("[SEND] 业务任务 ID = {}（Random(now ms).nextLong()）", task_id);
    let result = async {
        // 2) BLE 连接收方：读 DeviceInfo、写加密后的 P2pInfo（带重试）
        let session = bluer::Session::new().await.context("连接 BlueZ 失败")?;
        let adapter = session.default_adapter().await.context("找不到蓝牙适配器")?;
        let addr: bluer::Address = job
            .device
            .address
            .parse()
            .map_err(|_| anyhow!("设备地址非法: {}", job.device.address))?;
        let (dev, info) = ble_client::read_device_info(&adapter, addr).await?;
        // ===== [CAP] 采集点：发送方向收到的 DeviceInfo 与对端公钥 =====
        tracing::info!("[CAP][SEND-DEVINFO] 收到 DeviceInfo = {info}");
        tracing::info!("[CAP][SEND-DEVINFO] peer_key = {:?}", ble_client::peer_key(&info).map(|k| format!("{}...(长度{})", &k[..k.len().min(20)], k.len())));

        let port = free_port().await?;
        let info_json = p2p_info_json(&group, port, &device_id, ble_client::peer_key(&info))?;
        // ===== [CAP] 采集点：P2pInfo 加密前后对照 =====
        tracing::info!("[CAP][SEND-P2P-PLAIN] 明文凭据(发送前): id={} ssid={} psk={} mac={} port={} freq={}MHz",
            device_id, group.ssid, group.psk, group.mac, port, group.freq);
        tracing::info!("[CAP][SEND-P2P-FINAL] 最终写入值(可能加密) = {info_json}");
        ble_client::write_p2p_info(&dev, &info_json).await?;
        emit(Event::WaitingReceiver {
            port,
            ip: group_ip.clone(),
            ssid: group_ssid.clone(),
            psk: group_psk.clone(),
        });
        Ok::<u16, anyhow::Error>(port)
    }
    .await;

    let port = match result {
        Ok(p) => p,
        Err(e) => {
            p2p_go::stop_group(&group_ifname).await;
            emit(Event::Finished);
            return Err(e);
        }
    };

    // 3) 启动 WSS + HTTPS 服务，等手机连接/下载/status
    let result = async {
        let cfg = SenderConfig {
            task_id: task_id.clone(),
            sender_id: device_id.clone(),
            files: job.files.clone(),
            sender_name: job.sender_name.clone(),
            bind: group_ip.clone(),
            port,
        };
        let (tx, rx) = async_channel::unbounded::<SenderEvent>();
        let events_fwd = events.clone();
        let forward = tokio::spawn(async move {
            let emit = |e: Event| {
                let _ = events_fwd.try_send(e);
            };
            while let Ok(e) = rx.recv().await {
                match e {
                    SenderEvent::Started { port } => emit(Event::WaitingReceiver {
                        port,
                        ip: group_ip.clone(),
                        ssid: group_ssid.clone(),
                        psk: group_psk.clone(),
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
                    SenderEvent::Failed { reason } => emit(Event::Failed { reason }),
                }
            }
        });
        sender_transport::serve_session(cfg, tx).await?;
        forward.abort();
        Ok::<(), anyhow::Error>(())
    }
    .await;

    p2p_go::stop_group(&group_ifname).await;
    emit(Event::Finished);
    result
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
    port: u16,
    send_id: &str,
    peer_key: Option<&str>,
) -> Result<serde_json::Value> {
    let plain = json!({
        "id": send_id,
        "ssid": group.ssid,
        "psk": group.psk,
        "mac": group.mac,
        "port": port,
        "freq": group.freq,
    });
    mtapy_io::crypto::encrypt_p2p_info(&plain, peer_key)
}

/// 在独立线程 + tokio runtime 里启动一次发送任务。
pub fn spawn(job: SendJob, events: Sender<Event>) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("mtapy-send".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = events.try_send(Event::Failed {
                        reason: format!("创建 runtime 失败: {e}"),
                    });
                    return;
                }
            };
            if let Err(e) = rt.block_on(run(job, events.clone())) {
                warn!("[SEND-SVC] 发送失败: {e:#}");
                let _ = events.try_send(Event::Failed {
                    reason: format!("{e:#}"),
                });
            }
        })
        .expect("创建发送线程失败")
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
            ip: "10.42.0.1".into(),
            ifname: "wlp2s0".into(),
            freq: 2412,
        };
        let v = p2p_info_json(&g, 46321, "137898b99b2b4ee", None).unwrap();
        assert_eq!(v["ssid"], "DIRECT-AB");
        assert_eq!(v["port"], 46321);
        assert_eq!(v["id"], "137898b99b2b4ee");
        assert_eq!(v["freq"], 2412);
        assert!(v.get("key").is_none(), "无 key 时不应输出 key 字段");
    }

}
