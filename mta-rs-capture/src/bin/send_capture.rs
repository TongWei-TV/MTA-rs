//! 发送方向全量通信采集（采集专用，非产品代码）。
//!
//! 本机网卡不支持 P2P，正常发送会在 start_group() 直接失败，
//! 抓不到 BLE / WSS 数据。本工具用 `MTA_SEND_CAPTURE=1` 注入一个
//! 合成 P2P 组（仅用于让流程走到 BLE 写入 + WSS 服务），
//! 从而采集本机**发出**的通信数据，与接收方向做逐字节比对。
//!
//! 用法（仓库根目录）：
//!   ./run_send_capture.sh
//! 或指定设备地址：
//!   MTA_SEND_ADDR=XX:XX:... ./run_send_capture.sh

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{anyhow, Result};
use async_channel::unbounded;
use mta_rs_io::scan::{self, ScanMessage};
use mta_rs_sender::service::{self, Event, SendJob};
use tracing_subscriber::EnvFilter;

const CAPTURE_FILE: &str = "received_files/即时工具-2026-05-31-12_55_03.png";

fn init_logging() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_target(false)
        .with_timer(tracing_subscriber::fmt::time::SystemTime)
        .with_ansi(false)
        .init();
}

#[tokio::main]
async fn main() -> Result<()> {
    init_logging();
    println!("================================================================");
    println!("  MTA 发送方向全量通信采集（采集专用）");
    println!("================================================================");
    println!("  [CAP] 日志 = 本机发出的原始数据 + 解析结果");
    println!("  注入合成 P2P 组（本机网卡不支持真实 P2P）；");
    println!("  接收端会收到凭据但连不上热点 → 预期超时/失败，属正常现象。");
    println!();

    let file = PathBuf::from(CAPTURE_FILE);
    if !file.exists() {
        return Err(anyhow!("待发送文件不存在: {}", file.display()));
    }
    let size = std::fs::metadata(&file)?.len();
    println!("  待发送文件: {} ({} 字节)", file.display(), size);

    // 找目标设备：优先环境变量指定地址，否则扫描匹配名字含 "meizu" 的设备
    let device = find_device().await?;
    println!(
        "  目标设备: {} ({}) RSSI={}",
        device.name, device.address, device.rssi
    );
    println!();
    println!("  >>> 请在 meizu17 上打开互传「接收」界面等待");
    println!("  >>> 采集开始…");
    println!();

    let (tx, rx) = unbounded::<Event>();
    let job = SendJob {
        device,
        files: vec![file],
        sender_name: mta_rs_core::system_device_name(),
        ap_p2p_emulation: true,
        auto_resend_credentials: true,
        cancel: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
    };
    let handle = service::spawn(job, tx);

    // 打印事件直到任务结束
    let mut finished = false;
    while !finished {
        match tokio::time::timeout(Duration::from_secs(240), rx.recv()).await {
            Ok(Ok(ev)) => match ev {
                Event::Preparing { device, mode } => {
                    println!("[CAP][SEND-EVT] Preparing: {device} mode={}", mode.label())
                }
                Event::WaitingReceiver {
                    port,
                    ip,
                    ssid,
                    psk,
                    mode,
                } => {
                    println!(
                        "[CAP][SEND-EVT] WaitingReceiver: port={port} ip={ip} ssid={ssid} psk={psk} mode={}",
                        mode.label()
                    );
                }
                Event::RequestSent => println!("[CAP][SEND-EVT] sendRequest 已发出"),
                Event::Progress { transferred, total } => {
                    tracing::info!("[CAP][SEND-EVT] Progress {transferred}/{total}");
                }
                Event::Completed => println!("[CAP][SEND-EVT] Completed"),
                Event::Rejected { reason } => println!("[CAP][SEND-EVT] Rejected: {reason}"),
                Event::Incomplete => println!("[CAP][SEND-EVT] Incomplete（对方未收齐）"),
                Event::Cancelled => println!("[CAP][SEND-EVT] Cancelled（本机取消）"),
                Event::Failed { reason } => println!("[CAP][SEND-EVT] Failed: {reason}"),
                Event::Finished => {
                    println!("[CAP][SEND-EVT] Finished —— 采集结束");
                    finished = true;
                }
            },
            Ok(Err(_)) => break,
            Err(_) => {
                println!("[CAP][SEND-EVT] 事件等待超时（240s）—— 强制结束");
                finished = true;
            }
        }
    }

    let _ = handle.join();
    println!("采集结束");
    Ok(())
}

async fn find_device() -> Result<mta_rs_io::scan::FoundDevice> {
    if let Ok(addr) = std::env::var("MTA_SEND_ADDR") {
        return Ok(mta_rs_io::scan::FoundDevice::new(addr.clone(), addr, -60));
    }
    let rx = scan::spawn_scan(Duration::from_secs(8));
    let mut best: Option<mta_rs_io::scan::FoundDevice> = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
            Ok(Ok(ScanMessage::Devices(list))) => {
                for d in list {
                    println!("[CAP][SCAN] 发现设备: {} ({}) RSSI={}", d.name, d.address, d.rssi);
                    if d.name.to_ascii_lowercase().contains("meizu") {
                        if best.as_ref().map(|b| d.rssi > b.rssi).unwrap_or(true) {
                            best = Some(d);
                        }
                    }
                }
                if best.is_some() {
                    break;
                }
            }
            Ok(Ok(ScanMessage::Failed(e))) => {
                println!("[CAP][SCAN] 扫描失败: {e}");
                break;
            }
            Ok(Err(_)) => break,
            Err(_) => {}
        }
    }
    best.ok_or_else(|| anyhow!("未扫描到 meizu17（可用 MTA_SEND_ADDR 指定 MAC）"))
}
